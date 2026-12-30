#!/usr/bin/env python3
"""One NEW 8 GiB raw image on an explicitly approved disposable Mac runner."""
import argparse
import ctypes as C
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import stat
import sys
import tempfile

import full_image_probe as full
import owned_media_probe as media


def image_device(info, backing, expected):
    """Positive image ownership, allowing only its bounded unmounted GPT children."""
    images = info.get('images') if isinstance(info,dict) else None
    if not isinstance(images,list): raise RuntimeError('owned image inventory is incomplete')
    matches = [i for i in images if i.get('image-path') == str(backing.resolve())]
    if not matches: return None
    if len(matches)!=1: raise RuntimeError('owned image mapping is ambiguous')
    entities = matches[0].get('system-entities')
    if not isinstance(entities,list) or not 1<=len(entities)<=6:
        raise RuntimeError('unexpected owned whole-image topology')
    nodes = [i.get('dev-entry') for i in entities]
    if (nodes.count(expected)!=1 or len(set(nodes))!=len(nodes)
            or any(not isinstance(n,str) or (n!=expected and not re.fullmatch(re.escape(expected)+r's[1-5]',n)) for n in nodes)
            or any(i.get('mount-point') for i in entities)):
        raise RuntimeError('owned image has foreign, duplicate or mounted entities')
    return expected


def registry_id(device):
    """Read-only kernel identity for the creation-bound whole BSD name."""
    if not re.fullmatch(r'/dev/disk(?:0|[1-9][0-9]{0,9})',device):
        raise RuntimeError('invalid owned whole-device name')
    library = C.CDLL('/System/Library/Frameworks/IOKit.framework/IOKit')
    signatures = {
        'IOBSDNameMatching': ([media.U32,media.U32,C.c_char_p],media.PTR),
        'IOServiceGetMatchingService': ([media.U32,media.PTR],media.U32),
        'IOObjectConformsTo': ([media.U32,C.c_char_p],C.c_int),
        'IORegistryEntryGetRegistryEntryID': ([media.U32,C.POINTER(media.U64)],C.c_int),
        'IOObjectRelease': ([media.U32],C.c_int),
    }
    for name,(arguments,result) in signatures.items():
        function=getattr(library,name); function.argtypes=arguments; function.restype=result
    matching=library.IOBSDNameMatching(0,0,device.removeprefix('/dev/').encode('ascii'))
    if not matching: raise RuntimeError('owned IOMedia matching dictionary unavailable')
    service=library.IOServiceGetMatchingService(0,matching)  # Consumes matching.
    if not service: raise RuntimeError('owned IOMedia service disappeared')
    try:
        identity=media.U64()
        if (not library.IOObjectConformsTo(service,b'IOMedia')
                or library.IORegistryEntryGetRegistryEntryID(service,C.byref(identity))!=0
                or not identity.value): raise RuntimeError('owned IOMedia registry identity unavailable')
        return identity.value
    finally:
        if library.IOObjectRelease(service)!=0: raise RuntimeError('owned IOMedia reference release failed')


def backing_identity(backing, identity):
    value=backing.lstat()
    if (not stat.S_ISREG(value.st_mode) or value.st_nlink!=1 or value.st_size!=full.CAPACITY
            or (value.st_dev,value.st_ino)!=identity):
        raise RuntimeError('owned raw backing identity changed')


def cleanup(ownership, kernel_identity, expected_registry, device, backing, identity, folder, settled):
    if not settled:
        raise RuntimeError('writer outcome/cleanup unknown; no concurrent detach or backing deletion')
    backing_identity(backing,identity)
    if ownership()!=device or kernel_identity()!=expected_registry:
        raise RuntimeError('owned image or registry identity changed before cleanup')
    media.command('/usr/bin/hdiutil','detach',device)  # One non-forced attempt only.
    if ownership() is not None: raise RuntimeError('owned image remains attached after cleanup')
    backing_identity(backing,identity)
    backing.unlink(); folder.rmdir()


def probe():
    full.hosted()
    if sys.platform!='darwin' or os.environ.get('NIBOS_FULL_IMAGE_APPROVED')!='true':
        raise RuntimeError('explicit approved Mac 8 GiB fixture is required')
    if os.geteuid()!=0: raise RuntimeError('requires approved disposable runner root; never requests elevation')
    import fcntl
    import struct
    document=full.inputs()
    worker=full.ROOT/'tools/full-image-worker/target/release/nibos-owned-full-image-worker'
    if worker.is_symlink() or not worker.is_file(): raise RuntimeError('build the current fixed release worker first')
    if shutil.disk_usage(full.ROOT/'out').free < full.CAPACITY+1024*full.MIB:
        raise RuntimeError('insufficient owned backing-image headroom')
    if shutil.disk_usage(tempfile.gettempdir()).free < max(i['compressed_bytes'] for i in document['images'])+1024*full.MIB:
        raise RuntimeError('insufficient anonymous-source snapshot headroom')
    folder=Path(tempfile.mkdtemp(prefix='owned-full-image-',dir=full.ROOT/'out'))
    backing=folder/'owned.img'
    with backing.open('xb') as stream: stream.truncate(full.CAPACITY)
    value=backing.lstat(); identity=(value.st_dev,value.st_ino)
    attached=plistlib.loads(media.command('/usr/bin/hdiutil','attach','-imagekey',
        'diskimage-class=CRawDiskImage','-nomount','-nobrowse','-readwrite','-plist',str(backing)))
    def inventory(): return plistlib.loads(media.command('/usr/bin/hdiutil','info','-plist'))
    # Blank initial topology must contain exactly one whole node, no children.
    device=media.mac_device(attached,inventory(),backing)
    def ownership(): return image_device(inventory(),backing,device)
    def kernel_identity(): return registry_id(device)
    expected_registry=kernel_identity()
    raw='/dev/r'+device.removeprefix('/dev/')
    value=os.lstat(raw)
    if not stat.S_ISCHR(value.st_mode): raise RuntimeError('owned raw node is not a character device')
    raw_identity=(value.st_dev,value.st_ino,value.st_rdev)
    def opened(writable):
        backing_identity(backing,identity)
        if ownership()!=device or kernel_identity()!=expected_registry:
            raise RuntimeError('owned attachment changed before data access')
        metadata=plistlib.loads(media.command('/usr/sbin/diskutil','info','-plist',device))
        observation=media.validate_mac_identity(metadata,device)
        if type(observation['total_size']) is not int or observation['total_size']!=full.CAPACITY:
            raise RuntimeError('owned whole-image capacity changed')
        fd=os.open(raw,(os.O_RDWR if writable else os.O_RDONLY)|os.O_CLOEXEC|os.O_NOFOLLOW)
        try:
            current=os.lstat(raw); actual=os.fstat(fd)
            if (not stat.S_ISCHR(actual.st_mode) or not stat.S_ISCHR(current.st_mode)
                    or any((s.st_dev,s.st_ino,s.st_rdev)!=raw_identity for s in (actual,current))):
                raise RuntimeError('opened raw descriptor identity changed')
            sector=struct.unpack('=I',fcntl.ioctl(fd,0x40046418,bytes(4)))[0]
            count=struct.unpack('=Q',fcntl.ioctl(fd,0x40086419,bytes(8)))[0]
            if sector!=512 or count*sector!=full.CAPACITY or kernel_identity()!=expected_registry or ownership()!=device:
                raise RuntimeError('opened raw geometry or attachment changed')
            result=fd; fd=None
            return result
        finally:
            if fd is not None: os.close(fd)
    settled, failures, observations=True,[],[]
    try:
        for edition,image in enumerate(document['images'],1):
            full.checkpoint('image_write_start',edition)
            fd=opened(True); settled=False
            result=full.transferred_worker(worker,image,fd)
            receipt=full.validate_result(result,image)
            settled=True  # Retained process exited and product lease release succeeded.
            if receipt['outcome']!='complete' or receipt['card_may_be_incomplete'] or receipt.get('error') is not None:
                raise RuntimeError('owned full-image transaction did not complete')
            full.checkpoint('image_released',edition)
            reader=opened(False)
            try:
                digest=full.read_digest(reader,image['raw_bytes'])
                if digest!=image['raw_sha256']: raise RuntimeError('independent all-byte native readback mismatch')
                full.verify_zero(reader,image['data_start']); full.verify_zero(reader,full.CAPACITY-full.MIB)
            finally: os.close(reader)
            # An additional independent regular-file view, after the product's
            # synchronize/release, observes backing bytes without a raw-handle cache.
            backing_identity(backing,identity)
            with backing.open('rb',buffering=0) as stream:
                if full.read_digest(stream.fileno(),image['raw_bytes'])!=image['raw_sha256']:
                    raise RuntimeError('independent backing-file readback mismatch')
                full.verify_zero(stream.fileno(),image['data_start'])
                full.verify_zero(stream.fileno(),full.CAPACITY-full.MIB)
            observations.append({'image':image['name'],'raw_bytes':image['raw_bytes'],'raw_sha256':digest,
                'native_transaction_completed':True,'independent_all_image_bytes_matched':True,
                'backing_file_bytes_matched':True,'fresh_data_markers_cleared':True,'shared_release_completed':True})
            full.checkpoint('image_verified',edition)
            full.checkpoint('provision_write_start',edition)
            fd=opened(True); settled=False
            receipt=full.validate_result(full.transferred_worker(worker,image,fd,'complete'),image,'complete')
            settled=True
            if receipt['outcome']!='complete' or receipt['card_may_be_incomplete'] or receipt.get('error') is not None:
                raise RuntimeError('provisioned full-image transaction did not complete')
            full.checkpoint('provision_released',edition)
            reader=opened(False)
            try: observations[-1]['provisioning']=full.verify_provisioned(reader,image)
            finally: os.close(reader)
            backing_identity(backing,identity)
            with backing.open('rb',buffering=0) as stream:
                full.verify_provisioned(stream.fileno(),image)
            observations[-1]['provisioning']['backing_file_matched']=True
            full.checkpoint('provision_verified',edition)
        import full_backup_probe
        backup_state={'settled':True}
        try: backup=full_backup_probe.checks(worker,opened,backup_state)
        finally: settled=backup_state['settled']
    except Exception as error: failures.append(error)
    try: cleanup(ownership,kernel_identity,expected_registry,device,backing,identity,folder,settled)
    except Exception as error: failures.append(error)
    if failures: raise ExceptionGroup('owned Mac full-image transaction or cleanup failed',failures)
    return {'candidate':os.environ.get('GITHUB_SHA'),'release':document['release'],'owned_virtual_bytes':full.CAPACITY,
        'virtual_disks_created':1,'images':observations,'owned_raw_image_detached_and_removed':True,
        'worker_sha256':hashlib.sha256(worker.read_bytes()).hexdigest(),'provisioning_tested':True,
        'backup_tested':True,'backup':backup,'partition_arrival_qualified':False,'production_admission_tested':False,
        'installed_helper_used':False,'physical_reader_qualified':False,'hardware_qualified':False}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-approved-owned-full-image',action='store_true',required=True)
    parser.parse_args()
    print(json.dumps(probe(),sort_keys=True))


if __name__=='__main__': main()
