import hashlib
import importlib.util
import json
import lzma
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

spec=importlib.util.spec_from_file_location('full_backup_probe',Path(__file__).parent/'native/full_backup_probe.py')
probe=importlib.util.module_from_spec(spec); spec.loader.exec_module(probe)


class FullBackupProbeTests(unittest.TestCase):
    def result(self,interrupt=False):
        return {'kind':'owned-native-whole-card-backup','owned_virtual_bytes':probe.full.CAPACITY,
            'case':'interrupted' if interrupt else 'complete','captured_bytes':probe.full.MIB if interrupt else probe.full.CAPACITY,
            'raw_sha256':None if interrupt else 'a'*64,'format':'nibos-card-backup-v1',
            'archive_published':not interrupt,'source_release_completed':True,'read_only_capability':True,
            'installed_helper_used':False,'production_admission_tested':False,'hardware_qualified':False}

    def test_wrong_capacity_release_identity_or_excess_claims_cannot_settle_source(self):
        for interrupt in (False,True):
            good=self.result(interrupt); probe.result_scope(good,'a'*64,interrupt)
            for key,value in [('source_release_completed',False),('read_only_capability',1),
                              ('captured_bytes',1),('owned_virtual_bytes',True),('raw_sha256','b'*64),
                              ('archive_published',interrupt),('installed_helper_used',True),('hardware_qualified',True)]:
                with self.subTest(interrupt=interrupt,key=key),self.assertRaises(RuntimeError):
                    probe.result_scope(good|{key:value},'a'*64,interrupt)

    def archive(self,directory,raw):
        archive=directory/'card.img.xz'; manifest=directory/'card.img.xz.manifest.json'
        archive.write_bytes(lzma.compress(raw,preset=0))
        value={'format':'nibos-card-backup-v1','archive':archive.name,'raw_bytes':len(raw),
               'raw_sha256':hashlib.sha256(raw).hexdigest(),'archive_sha256':hashlib.sha256(archive.read_bytes()).hexdigest()}
        manifest.write_text(json.dumps(value))
        return archive,manifest,value

    def test_real_xz_and_manifest_verify_then_only_owned_pair_is_removed(self):
        raw=b'nontrivial backup bytes'*512
        with tempfile.TemporaryDirectory() as temporary:
            directory=Path(temporary)/'owned'; directory.mkdir()
            archive,manifest,value=self.archive(directory,raw)
            with patch.object(probe.full,'CAPACITY',len(raw)):
                verified=probe.verify_archive(directory,value['raw_sha256'])
                self.assertEqual(verified['archive_sha256'],value['archive_sha256'])
                probe.remove_verified(directory,verified)
            self.assertFalse(directory.exists())

    def test_integrity_oracle_rejects_valid_compressed_hash_with_bad_expansion(self):
        raw=b'owned raw backup'*512
        for fault in ('truncated','trailing','concatenated','too-long','wrong-content','wrong-raw','bool-length'):
            with self.subTest(fault=fault),tempfile.TemporaryDirectory() as temporary:
                directory=Path(temporary); archive,manifest,value=self.archive(directory,raw)
                packed=archive.read_bytes()
                if fault=='truncated': packed=packed[:-1]
                elif fault=='trailing': packed+=b'X'
                elif fault=='concatenated': packed+=lzma.compress(b'other stream')
                elif fault=='too-long': packed=lzma.compress(raw+b'X')
                elif fault=='wrong-content': packed=lzma.compress(b'X'+raw[1:])
                elif fault=='wrong-raw': value['raw_sha256']='b'*64
                else: value['raw_bytes']=True
                archive.write_bytes(packed); value['archive_sha256']=hashlib.sha256(packed).hexdigest()
                manifest.write_text(json.dumps(value))
                with patch.object(probe.full,'CAPACITY',len(raw)),self.assertRaises((RuntimeError,lzma.LZMAError)):
                    probe.verify_archive(directory,hashlib.sha256(raw).hexdigest())
                self.assertTrue(archive.exists()); self.assertTrue(manifest.exists())

    def test_replaced_or_foreign_namespace_prevents_all_backup_deletion(self):
        for kind in ('extra','alias'):
            with self.subTest(kind=kind),tempfile.TemporaryDirectory() as temporary:
                directory=Path(temporary)/'owned'; directory.mkdir()
                archive,manifest,value=self.archive(directory,b'control bytes')
                with patch.object(probe.full,'CAPACITY',len(b'control bytes')):
                    verified=probe.verify_archive(directory,value['raw_sha256'])
                if kind=='extra':
                    foreign=directory/'foreign'; foreign.write_bytes(b'PRESERVE')
                else:
                    foreign=Path(temporary)/'foreign'; foreign.write_bytes(b'PRESERVE')
                    archive.unlink(); archive.symlink_to(foreign)
                with self.assertRaises(RuntimeError): probe.remove_verified(directory,verified)
                self.assertEqual(foreign.read_bytes(),b'PRESERVE'); self.assertTrue(manifest.exists())

    def test_insufficient_measured_space_rejects_before_any_source_open(self):
        with tempfile.TemporaryDirectory() as temporary:
            opened=Mock(); state={'settled':True}
            with patch.object(probe,'DIRECTORY',Path(temporary)/'absent'), \
                    patch.object(probe.shutil,'disk_usage',return_value=type('Usage',(),{'free':1})()):
                with self.assertRaisesRegex(RuntimeError,'measured capacity'): probe.checks(Path('fixed-worker'),opened,state)
            opened.assert_not_called(); self.assertTrue(state['settled'])

    def test_unknown_backup_worker_prevents_archive_verification_and_cleanup_authority(self):
        with tempfile.TemporaryDirectory() as temporary,tempfile.TemporaryFile() as stream:
            stream.write(b'x'*4096); stream.flush(); state={'settled':True}
            def transfer(worker,arguments,fd):
                os.close(fd)
                raise probe.full.UnknownWorker('controlled unknown outcome')
            with patch.object(probe,'DIRECTORY',Path(temporary)/'absent'),patch.object(probe.full,'CAPACITY',4096), \
                    patch.object(probe.shutil,'disk_usage',return_value=type('Usage',(),{'free':2**32})()), \
                    patch.object(probe.full,'transferred_command',side_effect=transfer),patch.object(probe,'verify_archive') as verification:
                with self.assertRaises(probe.full.UnknownWorker):
                    probe.checks(Path('fixed-worker'),lambda writable: os.dup(stream.fileno()),state)
            self.assertFalse(state['settled']); verification.assert_not_called()


if __name__=='__main__': unittest.main()
