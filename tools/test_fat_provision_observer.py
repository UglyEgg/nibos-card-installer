import importlib.util
import os
from pathlib import Path
import struct
import tempfile
import unittest

spec=importlib.util.spec_from_file_location('fat_provision_observer',Path(__file__).parent/'native/fat_provision_observer.py')
observer=importlib.util.module_from_spec(spec); spec.loader.exec_module(observer)


class FatProvisionObserverTests(unittest.TestCase):
    def directory(self,payload,cluster):
        alias=b'PROVIS~1TOM'; checksum=0
        for value in alias: checksum=(((checksum&1)<<7)+(checksum>>1)+value)&255
        encoded='provision.toml'.encode('utf-16-le')+bytes(2)
        encoded+=b'\xff\xff'*((26-len(encoded)//2)%13)
        slots=[]
        for index in reversed(range(len(encoded)//26)):
            long=bytearray(32); long[0]=index+1 | (0x40 if not slots else 0)
            long[11:14]=bytes([15,0,checksum]); chunk=encoded[index*26:(index+1)*26]
            long[1:11],long[14:26],long[28:32]=chunk[:10],chunk[10:22],chunk[22:26]
            slots.append(bytes(long))
        short=bytearray(32); short[:11]=alias; short[11]=32
        struct.pack_into('<H',short,26,cluster&0xffff); struct.pack_into('<H',short,20,cluster>>16)
        struct.pack_into('<I',short,28,len(payload))
        return b''.join(slots)+bytes(short)

    def fixture(self,stream,kind=16,payload=b'[wifi]\nssid = "test network"\npassword = "synthetic-only"\n'):
        total,reserved,fat_sectors,root_entries=(5000,1,20,32) if kind==16 else (70000,32,550,0)
        start,length=512,total*512
        stream.truncate(start+length)
        boot=bytearray(512); boot[510:]=b'\x55\xaa'
        struct.pack_into('<H',boot,11,512); boot[13]=1
        struct.pack_into('<H',boot,14,reserved); boot[16]=2
        struct.pack_into('<H',boot,17,root_entries)
        if kind==16:
            struct.pack_into('<H',boot,19,total); struct.pack_into('<H',boot,22,fat_sectors)
        else:
            struct.pack_into('<I',boot,32,total); struct.pack_into('<I',boot,36,fat_sectors)
            struct.pack_into('<I',boot,44,2)
        stream.seek(start); stream.write(boot)
        data_sector=reserved+2*fat_sectors+(root_entries*32+511)//512
        first=2 if kind==16 else 3
        clusters=(len(payload)+511)//512
        for copy in range(2):
            offset=start+(reserved+copy*fat_sectors)*512
            for cluster in range(2,first+clusters):
                next_value=cluster+1 if first<=cluster<first+clusters-1 else (0xffff if kind==16 else 0x0fffffff)
                stream.seek(offset+cluster*(kind//8)); stream.write(next_value.to_bytes(kind//8,'little'))
        directory=self.directory(payload,first)
        root_sector=reserved+2*fat_sectors if kind==16 else data_sector
        stream.seek(start+root_sector*512); stream.write(directory)
        stream.seek(start+(data_sector+first-2)*512); stream.write(payload)
        stream.flush()
        return {'start':start,'length':length,'first':first,'root':start+root_sector*512,
                'fat':start+reserved*512,'fat_sectors':fat_sectors,'payload':payload}

    def observe(self,stream,meta):
        return observer.provision_bytes(stream.fileno(),meta['start'],meta['length'])

    def test_real_regular_file_fat16_and_sparse_fat32_root_and_multicluster_file(self):
        for kind in (16,32):
            for payload in (b'[wifi]\nssid = "test network"\n',b'x'*700):
                with self.subTest(kind=kind,size=len(payload)),tempfile.TemporaryFile() as stream:
                    meta=self.fixture(stream,kind,payload)
                    self.assertEqual(self.observe(stream,meta),payload)

    def test_missing_duplicate_and_mismatched_lfn_are_rejected(self):
        for kind in ('missing','duplicate','lfn_checksum','lfn_order'):
            with self.subTest(kind=kind),tempfile.TemporaryFile() as stream:
                meta=self.fixture(stream)
                if kind=='missing': stream.seek(meta['root']); stream.write(bytes(96))
                elif kind=='duplicate':
                    stream.seek(meta['root']+96); stream.write(self.directory(meta['payload'],meta['first']))
                elif kind=='lfn_checksum': stream.seek(meta['root']+13); stream.write(b'X')
                else: stream.seek(meta['root']); stream.write(b'\x43')
                stream.flush()
                with self.assertRaises(ValueError): self.observe(stream,meta)

    def test_loop_free_bad_cluster_and_disagreeing_fat_copies_are_rejected(self):
        for value,mirror in ((2,True),(0,True),(0xfff7,True),(3,False)):
            with self.subTest(value=value,mirror=mirror),tempfile.TemporaryFile() as stream:
                meta=self.fixture(stream)
                for copy in range(2 if mirror else 1):
                    stream.seek(meta['fat']+copy*meta['fat_sectors']*512+4)
                    stream.write(value.to_bytes(2,'little'))
                stream.flush()
                with self.assertRaises(ValueError): self.observe(stream,meta)

    def test_wrong_span_short_backing_and_directory_length_disagreement_are_rejected(self):
        with tempfile.TemporaryFile() as stream:
            meta=self.fixture(stream)
            for start,length in ((-1,meta['length']),(513,meta['length']),(512,513),(512,512)):
                with self.assertRaises(ValueError): observer.provision_bytes(stream.fileno(),start,length)
            stream.seek(meta['root']+64+28); stream.write((700).to_bytes(4,'little')); stream.flush()
            with self.assertRaises(ValueError): self.observe(stream,meta)
            stream.truncate(meta['root']+64); stream.flush()
            with self.assertRaises(ValueError): self.observe(stream,meta)

    def test_read_only_observer_changes_neither_bytes_nor_file_length(self):
        with tempfile.TemporaryDirectory() as temporary:
            path=Path(temporary)/'ordinary-fat-fixture'
            with path.open('w+b') as stream: meta=self.fixture(stream)
            original=path.read_bytes()
            fd=os.open(path,os.O_RDONLY)
            try: self.assertEqual(observer.provision_bytes(fd,meta['start'],meta['length']),meta['payload'])
            finally: os.close(fd)
            self.assertEqual(path.read_bytes(),original)


if __name__=='__main__': unittest.main()
