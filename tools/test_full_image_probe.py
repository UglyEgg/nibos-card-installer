import copy
import hashlib
import importlib.util
import json
import lzma
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import zlib

spec=importlib.util.spec_from_file_location('full_image_probe',Path(__file__).parent/'native/full_image_probe.py')
fixture=importlib.util.module_from_spec(spec); spec.loader.exec_module(fixture)


class FullImageProbeTests(unittest.TestCase):
    def test_checkpoints_are_bounded_metadata_and_do_not_replace_receipts(self):
        import contextlib,io
        output=io.StringIO()
        with contextlib.redirect_stdout(output),patch.object(fixture.sys,'stderr',new=io.StringIO()) as diagnostic:
            fixture.checkpoint('image_write_start',1)
            self.assertEqual(json.loads(diagnostic.getvalue()),
                {'owned_media_checkpoint':'image_write_start','edition':1})
            self.assertEqual(output.getvalue(),'')
            before=diagnostic.getvalue()
            for stage,edition in [('secret-value',None),('image_released',True),('image_released',3)]:
                with self.assertRaises(ValueError): fixture.checkpoint(stage,edition)
            self.assertEqual(diagnostic.getvalue(),before)
        with self.assertRaises(RuntimeError):
            fixture.validate_result({'owned_media_checkpoint':'image_released','edition':1},{})

    def test_provisioning_oracle_checks_all_inputs_and_rejects_nonboot_changes(self):
        from test_fat_provision_observer import FatProvisionObserverTests
        with tempfile.TemporaryDirectory() as temporary:
            folder=Path(temporary); actual=folder/'owned-ordinary-file'
            payload=('[wifi]\nssid = "nibOS CI network"\npassword = "synthetic-only-password"\n'
                     '[ssh]\nauthorized_keys = ["'+fixture.PUBLIC_KEY+'"]\n').encode()
            with actual.open('w+b') as stream:
                meta=FatProvisionObserverTests().fixture(stream,payload=payload)
                stream.seek(0); stream.write(b'P'*512)
                end=meta['start']+meta['length']
                stream.seek(end); stream.write(b'S'*fixture.MIB); stream.flush()
            raw=actual.read_bytes(); capacity=len(raw)+3*fixture.MIB
            compressed=folder/'ordinary.img.xz'; compressed.write_bytes(lzma.compress(raw,preset=0))
            image={'name':compressed.name,'raw_bytes':len(raw),'raw_sha256':hashlib.sha256(raw).hexdigest(),
                   'data_start':len(raw)+fixture.MIB}
            with actual.open('r+b') as stream: stream.truncate(capacity)
            with patch.object(fixture,'INPUT',folder),patch.object(fixture,'CAPACITY',capacity), \
                    patch.object(fixture,'boot_span',return_value=(meta['start'],meta['length'])):
                with actual.open('rb',buffering=0) as stream:
                    self.assertTrue(fixture.verify_provisioned(stream.fileno(),image)['wifi_name_password_and_ssh_key_matched'])
                for offset in (17,end+17):
                    with actual.open('r+b') as stream:
                        stream.seek(offset); old=stream.read(1); stream.seek(offset); stream.write(b'X')
                    with actual.open('rb',buffering=0) as stream,self.assertRaisesRegex(RuntimeError,'outside the boot'):
                        fixture.verify_provisioned(stream.fileno(),image)
                    with actual.open('r+b') as stream: stream.seek(offset); stream.write(old)
                # All non-boot bytes still agree, but the independently read
                # provision file contains a different synthetic password.
                with actual.open('r+b') as stream:
                    changed=payload.replace(b'synthetic-only-password',b'different-only-password')
                    self.assertEqual(len(changed),len(payload))
                    stream.seek(meta['start']+(1+2*20+2)*512); stream.write(changed)
                with actual.open('rb',buffering=0) as stream,self.assertRaisesRegex(RuntimeError,'synthetic inputs'):
                    fixture.verify_provisioned(stream.fileno(),image)

    def test_unapproved_or_wrong_host_cannot_create_inputs_or_native_media(self):
        with patch.object(fixture,'hosted',side_effect=RuntimeError('wrong host')), \
             patch.object(fixture.media,'windows_api') as native, patch.object(fixture.release,'metadata') as network:
            with self.assertRaises(RuntimeError): fixture.probe()
            with self.assertRaises(RuntimeError): fixture.prepare()
            native.assert_not_called(); network.assert_not_called()
        for arguments in ([],['--run-approved-owned-full-image'],['--target',r'\\.\PhysicalDrive0']):
            env={k:v for k,v in os.environ.items() if k not in ('GITHUB_ACTIONS','RUNNER_ENVIRONMENT','NIBOS_FULL_IMAGE_APPROVED')}
            result=subprocess.run([sys.executable,fixture.__file__,*arguments],env=env,capture_output=True,timeout=5)
            self.assertNotEqual(result.returncode,0); self.assertEqual(result.stdout,b'')

    def table(self):
        data=bytearray(fixture.MIB); data[510:512]=b'\x55\xaa'
        raw_bytes=12*fixture.MIB
        for i,label in enumerate(['falcon','nibos-boot','nibos-root-a','nibos-root-b','nibos-state']):
            offset=1024+i*128; data[offset:offset+16]=bytes([1])*16
            struct.pack_into('<QQ',data,offset+32,2048*(i+1),2048*(i+1)+1023)
            encoded=label.encode('utf-16-le'); data[offset+56:offset+56+len(encoded)]=encoded
        data[512:520]=b'EFI PART'; struct.pack_into('<I',data,524,92)
        struct.pack_into('<QQ',data,536,1,raw_bytes//512-1)
        struct.pack_into('<QII',data,584,2,128,128)
        self.crcs(data)
        return data,raw_bytes

    def crcs(self,data):
        struct.pack_into('<I',data,600,zlib.crc32(data[1024:1024+128*128]))
        data[528:532]=bytes(4); struct.pack_into('<I',data,528,zlib.crc32(data[512:604]))

    def test_gpt_oracle_rejects_valid_crc_but_wrong_partition_contract(self):
        data,size=self.table()
        self.assertEqual(fixture.source_data_start(data,size),14*fixture.MIB)
        for kind in ('header_crc','table_crc','extra_partition','foreign_label','overlap'):
            bad=bytearray(data)
            if kind=='header_crc': bad[528]^=1
            elif kind=='table_crc': bad[1040]^=1
            elif kind=='extra_partition': bad[1024+5*128]=1; self.crcs(bad)
            elif kind=='foreign_label': bad[1080]=ord('x'); self.crcs(bad)
            else: struct.pack_into('<Q',bad,1024+128+32,1); self.crcs(bad)
            with self.subTest(kind=kind),self.assertRaises(ValueError): fixture.source_data_start(bad,size)

    def image(self):
        return {'compressed_sha256':'a'*64,'raw_sha256':'b'*64,'raw_bytes':7265583104,'data_start':7277117440}

    def result(self):
        image=self.image()
        return {'owned_virtual_bytes':fixture.CAPACITY,'case':'complete-no-provision',
            'source_and_transaction_implementation':'product-library','production_admission_tested':False,
            'installed_helper_used':False,'physical_reader_qualified':False,'normal_user_consent_qualified':False,
            'image':{'compressed_sha256':image['compressed_sha256'],'raw_sha256':image['raw_sha256'],
                'raw_bytes':image['raw_bytes'],'minimum_capacity':image['data_start']+fixture.MIB},
            'receipt':{'outcome':'complete','cleanup_completed':True,'card_may_be_incomplete':False,'error':None}}

    def test_wrong_source_overclaimed_scope_or_unknown_cleanup_is_not_a_release_receipt(self):
        value=self.result(); self.assertEqual(fixture.validate_result(value,self.image()),value['receipt'])
        for key,changed in [('owned_virtual_bytes',64*fixture.MIB),('case','complete'),
                            ('production_admission_tested',True),('installed_helper_used',True),('physical_reader_qualified',True)]:
            bad=copy.deepcopy(value); bad[key]=changed
            with self.assertRaises(RuntimeError): fixture.validate_result(bad,self.image())
        for key,changed in [('compressed_sha256','c'*64),('raw_bytes',1),('minimum_capacity',1),('raw_bytes',float(self.image()['raw_bytes']))]:
            bad=copy.deepcopy(value); bad['image'][key]=changed
            with self.assertRaises(RuntimeError): fixture.validate_result(bad,self.image())
        bad=copy.deepcopy(value); bad['receipt']['cleanup_completed']=False
        with self.assertRaisesRegex(RuntimeError,'no concurrent detach'): fixture.validate_result(bad,self.image())

    def test_independent_regular_file_readback_rejects_short_read_and_detects_byte_change(self):
        with tempfile.TemporaryFile() as stream:
            data=b'owned fixture bytes'*1024; stream.write(data); stream.flush()
            self.assertEqual(fixture.read_digest(stream.fileno(),len(data)),hashlib.sha256(data).hexdigest())
            with self.assertRaisesRegex(RuntimeError,'ended early'): fixture.read_digest(stream.fileno(),len(data)+1)
            stream.seek(17); stream.write(b'X'); stream.flush()
            self.assertNotEqual(fixture.read_digest(stream.fileno(),len(data)),hashlib.sha256(data).hexdigest())
        with tempfile.TemporaryFile() as stream:
            stream.write(bytes(fixture.MIB)); stream.flush()
            fixture.verify_zero(stream.fileno(),0)
            stream.seek(17); stream.write(b'X'); stream.flush()
            with self.assertRaises(RuntimeError): fixture.verify_zero(stream.fileno(),0)

    def test_unknown_writer_cannot_query_detach_close_or_delete_anything(self):
        api={'detach':Mock(),'close':Mock()}; physical=Mock(); backing=Mock(); folder=Mock()
        with self.assertRaisesRegex(RuntimeError,'no concurrent detach'):
            fixture.cleanup_owned(api,1,physical,'owned-device',backing,(1,2),folder,True,False)
        self.assertEqual(physical.mock_calls,[]); self.assertEqual(backing.mock_calls,[]); self.assertEqual(folder.mock_calls,[])
        api['detach'].assert_not_called(); api['close'].assert_not_called()

    def test_changed_device_never_detaches_and_failed_detach_never_deletes_backing(self):
        for changed in (True,False):
            api={'detach':Mock(return_value=5),'close':Mock()}; backing=Mock(); folder=Mock()
            physical=Mock(return_value='foreign-device' if changed else 'owned-device')
            with self.assertRaises(RuntimeError):
                fixture.cleanup_owned(api,1,physical,'owned-device',backing,(1,2),folder,True,True)
            api['close'].assert_not_called(); self.assertEqual(backing.mock_calls,[])
            if changed: api['detach'].assert_not_called()

    def test_successful_removal_requires_native_absence_and_original_owned_file(self):
        with tempfile.TemporaryDirectory() as temporary:
            folder=Path(temporary)/'owned'; folder.mkdir(); backing=folder/'owned.vhd'
            backing.write_bytes(b'ordinary unit placeholder, not a VHD')
            value=backing.stat(); identity=(value.st_dev,value.st_ino)
            api={'detach':Mock(return_value=0),'close':Mock(return_value=True)}
            physical=Mock(side_effect=['owned-device',None])
            fixture.cleanup_owned(api,1,physical,'owned-device',backing,identity,folder,True,True)
            self.assertFalse(folder.exists()); api['detach'].assert_called_once_with(1,0,0)

    def test_failed_attachment_with_a_live_device_cannot_close_or_delete_its_backing(self):
        api={'detach':Mock(),'close':Mock()}; backing=Mock(); folder=Mock()
        with self.assertRaisesRegex(RuntimeError,'attachment completion is uncertain'):
            fixture.cleanup_owned(api,1,Mock(return_value='owned-device'),None,backing,(1,2),folder,False,True)
        api['detach'].assert_not_called(); api['close'].assert_not_called()
        self.assertEqual(backing.mock_calls,[]); self.assertEqual(folder.mock_calls,[])


if __name__=='__main__': unittest.main()
