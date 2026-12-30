import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

spec=importlib.util.spec_from_file_location('mac_full_image_probe',Path(__file__).parent/'native/mac_full_image_probe.py')
fixture=importlib.util.module_from_spec(spec); spec.loader.exec_module(fixture)


class MacFullImageGuards(unittest.TestCase):
    def inventory(self,path,nodes):
        return {'images':[{'image-path':str(path.resolve()),'system-entities':nodes}]}

    def test_owned_mapping_accepts_only_the_original_whole_and_its_unmounted_children(self):
        path=Path('/ordinary-unit-fixture.img'); device='/dev/disk99'
        for nodes in ([{'dev-entry':device}], [{'dev-entry':device+'s1'},{'dev-entry':device}]):
            self.assertEqual(fixture.image_device(self.inventory(path,nodes),path,device),device)
        self.assertIsNone(fixture.image_device({'images':[]},path,device))
        cases=[[],[{'dev-entry':device+'s1'}],[{'dev-entry':device}]*2,
               [{'dev-entry':device},{'dev-entry':'/dev/disk0'}],
               [{'dev-entry':device},{'dev-entry':device+'s6'}],
               [{'dev-entry':device,'mount-point':'/Volumes/unexpected'}]]
        for nodes in cases:
            with self.subTest(nodes=nodes),self.assertRaises(RuntimeError):
                fixture.image_device(self.inventory(path,nodes),path,device)
        with self.assertRaises(RuntimeError): fixture.image_device({},path,device)
        duplicated=self.inventory(path,[{'dev-entry':device}]); duplicated['images']*=2
        with self.assertRaises(RuntimeError): fixture.image_device(duplicated,path,device)

    def test_unknown_writer_cannot_even_query_or_detach(self):
        ownership,kernel,backing,folder=Mock(),Mock(),Mock(),Mock()
        with patch.object(fixture.media,'command') as command:
            with self.assertRaisesRegex(RuntimeError,'no concurrent detach'):
                fixture.cleanup(ownership,kernel,42,'/dev/disk99',backing,(1,2),folder,False)
            command.assert_not_called()
        for value in (ownership,kernel,backing,folder): self.assertEqual(value.mock_calls,[])

    def test_mapping_or_registry_change_and_busy_detach_never_remove_backing(self):
        for kind in ('mapping','registry','busy','still-attached'):
            backing,folder=Mock(),Mock()
            ownership=Mock(return_value='/dev/disk0' if kind=='mapping' else '/dev/disk99')
            kernel=Mock(return_value=43 if kind=='registry' else 42)
            with patch.object(fixture,'backing_identity'),patch.object(fixture.media,'command') as command:
                if kind=='busy': command.side_effect=RuntimeError('busy')
                with self.subTest(kind=kind),self.assertRaises(RuntimeError):
                    fixture.cleanup(ownership,kernel,42,'/dev/disk99',backing,(1,2),folder,True)
                if kind in ('mapping','registry'): command.assert_not_called()
                else: command.assert_called_once_with('/usr/bin/hdiutil','detach','/dev/disk99')
                backing.unlink.assert_not_called(); folder.rmdir.assert_not_called()

    def test_removal_requires_native_absence_and_unchanged_backing(self):
        with tempfile.TemporaryDirectory() as temporary:
            folder=Path(temporary)/'owned'; folder.mkdir(); backing=folder/'owned.img'
            backing.write_bytes(b'ordinary regular-file cleanup control')
            value=backing.stat(); identity=(value.st_dev,value.st_ino)
            with patch.object(fixture.full,'CAPACITY',value.st_size),patch.object(fixture.media,'command') as command:
                fixture.cleanup(Mock(side_effect=['/dev/disk99',None]),Mock(return_value=42),42,
                                '/dev/disk99',backing,identity,folder,True)
                command.assert_called_once_with('/usr/bin/hdiutil','detach','/dev/disk99')
            self.assertFalse(folder.exists())

    def test_no_host_or_approval_cannot_create_media_and_no_target_argument_exists(self):
        with patch.object(fixture.full,'hosted',side_effect=RuntimeError('wrong host')), \
                patch.object(fixture.media,'command') as command,patch.object(fixture,'registry_id') as kernel:
            with self.assertRaises(RuntimeError): fixture.probe()
            command.assert_not_called(); kernel.assert_not_called()
        for arguments in ([],['--run-approved-owned-full-image'],['--target','/dev/disk0']):
            env={k:v for k,v in os.environ.items() if k not in ('GITHUB_ACTIONS','RUNNER_ENVIRONMENT','NIBOS_FULL_IMAGE_APPROVED')}
            result=subprocess.run([sys.executable,fixture.__file__,*arguments],env=env,capture_output=True,timeout=5)
            self.assertNotEqual(result.returncode,0); self.assertEqual(result.stdout,b'')

    @unittest.skipIf(sys.platform=='win32','POSIX descriptor transfer control')
    def test_real_regular_file_handoff_has_gate_eof_and_drops_api_credential(self):
        with tempfile.TemporaryDirectory() as temporary:
            worker=Path(temporary)/'observer'
            worker.write_text('#!/usr/bin/env python3\nimport os,json\n'
                'gate=int(os.environ["NIBOS_TEST_PREPARATION_GATE"])\n'
                'assert os.read(gate,2)==b"C" and os.read(gate,1)==b""\n'
                'assert "NIBOS_RELEASE_API_TOKEN" not in os.environ\n'
                'assert os.read(0,16)==b"owned test bytes"\n'
                'print(json.dumps({"handoff":True}))\n')
            worker.chmod(0o700)
            source=Path(temporary)/'bytes'; source.write_bytes(b'owned test bytes')
            fd=os.open(source,os.O_RDONLY)
            with patch.dict(os.environ,{'NIBOS_RELEASE_API_TOKEN':'synthetic-test-only'}):
                result=fixture.full.transferred_worker(worker,{'name':'unit-only','compressed_sha256':'a'*64,'compressed_bytes':1},fd)
            self.assertEqual(result,{'handoff':True})
            with self.assertRaises(OSError): os.fstat(fd)

    @unittest.skipIf(sys.platform=='win32','POSIX descriptor transfer control')
    def test_timeout_does_not_kill_unknown_writer(self):
        with tempfile.TemporaryFile() as stream:
            process=Mock(); process.communicate.side_effect=subprocess.TimeoutExpired('owned',900)
            with patch.object(fixture.full.subprocess,'Popen',return_value=process),patch.object(fixture.full.os,'write',return_value=1):
                with self.assertRaises(fixture.full.UnknownWorker):
                    fixture.full.transferred_worker(Path('unit-worker'),{'name':'unit','compressed_sha256':'a'*64,'compressed_bytes':1},os.dup(stream.fileno()))
            process.kill.assert_not_called(); process.terminate.assert_not_called(); process.wait.assert_not_called()


if __name__=='__main__': unittest.main()
