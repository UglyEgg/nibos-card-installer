#!/usr/bin/env python3
"""Opt-in Windows integration on one NEW 8 GiB VHD. No existing target argument."""
import argparse
import ctypes as C
import hashlib
import json
import lzma
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import current_release_probe as release
import owned_media_probe as media
import fat_provision_observer as fat

ROOT = Path(__file__).resolve().parents[2]
INPUT = ROOT / 'out/native-full-image-input'
CAPACITY = 8 * 1024**3
MIB = 1024**2
PUBLIC_KEY = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN5ZmKEUPNxLeq8mi7VYyk9F1oj1bV0G9Ae/s+H7Osnx nibos-ci'


def checkpoint(stage, edition=None):
    """Bounded diagnostic milestones only; never a receipt or cleanup authority."""
    stages={'image_write_start','image_released','image_verified',
            'provision_write_start','provision_released','provision_verified',
            'backup_hash_start','backup_capture_start','backup_released',
            'backup_verified','backup_interrupt_start','backup_interrupt_released',
            'backup_unchanged_check','backup_complete'}
    if stage not in stages or (edition is not None and (type(edition) is not int or edition not in (1,2))):
        raise ValueError('unsupported owned-media checkpoint')
    print(json.dumps({'owned_media_checkpoint':stage,'edition':edition},sort_keys=True),
          file=sys.stderr,flush=True)


def hosted():
    media.require_hosted_runner(os.environ)
    if sys.platform not in ('win32', 'darwin'):
        raise RuntimeError('requires a supported disposable native runner')


def source_data_start(prefix, raw_bytes):
    """Independent GPT CRC/entry observation; does not import the Rust parser."""
    if len(prefix) < 1024 or prefix[510:512] != b'\x55\xaa': raise ValueError('missing source MBR')
    header = prefix[512:1024]
    number = lambda data, offset, size: int.from_bytes(data[offset:offset+size], 'little')
    size = number(header,12,4)
    copy = bytearray(header[:size]); copy[16:20] = bytes(4)
    if (header[:8] != b'EFI PART' or not 92 <= size <= 512
            or zlib.crc32(copy) != number(header,16,4)
            or number(header,24,8) != 1 or number(header,32,8) != raw_bytes//512-1):
        raise ValueError('invalid source GPT header')
    offset, count, entry_size = number(header,72,8)*512, number(header,80,4), number(header,84,4)
    if not 6 <= count <= 128 or entry_size != 128 or offset+count*128 > len(prefix):
        raise ValueError('source GPT table outside its bound')
    table = prefix[offset:offset+count*128]
    if zlib.crc32(table) != number(header,88,4): raise ValueError('invalid source GPT table CRC')
    labels = ['falcon','nibos-boot','nibos-root-a','nibos-root-b','nibos-state']
    previous = 0
    for index,label in enumerate(labels):
        entry = table[index*128:(index+1)*128]
        start,end = number(entry,32,8),number(entry,40,8)
        if (not any(entry[:16]) or not previous < start <= end < raw_bytes//512-34
                or entry[56:128].decode('utf-16-le').split('\0')[0] != label):
            raise ValueError('unexpected source partition layout')
        previous = end
    if any(table[5*128:]): raise ValueError('unexpected additional source partition')
    # First-boot data begins after the system partitions and an 8 MiB gap,
    # rounded up to a 1 MiB boundary. Observe it independently of the worker.
    start = ((previous+1+16384+2047)//2048)*MIB
    if not raw_bytes < start or start+MIB > CAPACITY-MIB:
        raise ValueError('supported image does not fit this approved fixture')
    return start


def source_prefix(path):
    decoder=lzma.LZMADecompressor(format=lzma.FORMAT_XZ,memlimit=256*MIB)
    prefix=bytearray()
    with path.open('rb') as stream:
        while len(prefix)<MIB and not decoder.eof:
            data=stream.read(65536) if decoder.needs_input else b''
            if decoder.needs_input and not data: raise ValueError('short source prefix')
            prefix.extend(decoder.decompress(data,max_length=MIB-len(prefix)))
    return bytes(prefix)


def prepare():
    hosted()
    INPUT.mkdir(parents=True, exist_ok=False)
    tag, assets = release.select(json.loads(release.metadata(release.API,2*MIB)))
    sums_asset = assets[-1][0]
    sums = release.metadata(sums_asset['browser_download_url'],4*MIB)
    if len(sums) != sums_asset['size']: raise RuntimeError('checksum asset length changed')
    images = []
    for asset,_ in assets[:-1]:
        path = INPUT / asset['name']
        expected = release.expected_hash(sums,asset['name'])
        release.download(asset,path,expected)
        size,digest = release.independent_expansion(path)
        data_start = source_data_start(source_prefix(path),size)
        images.append({'name':asset['name'],'compressed_bytes':asset['size'],
            'compressed_sha256':expected,'raw_bytes':size,'raw_sha256':digest,'data_start':data_start})
    manifest = {'format':'owned-full-image-input-v1','candidate':os.environ.get('GITHUB_SHA'),
                'release':tag,'source':release.BASE+tag,'images':images}
    with (INPUT/'manifest.json').open('x') as stream: json.dump(manifest,stream,sort_keys=True)
    return manifest


def inputs():
    if INPUT.is_symlink() or not INPUT.is_dir(): raise RuntimeError('prepare fresh owned inputs first')
    report = INPUT/'manifest.json'
    if report.is_symlink() or report.stat().st_size > 16384: raise RuntimeError('invalid input manifest')
    document = json.loads(report.read_bytes())
    if (document.get('format') != 'owned-full-image-input-v1'
            or document.get('candidate') != os.environ.get('GITHUB_SHA')
            or not re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9][A-Za-z0-9.-]*)?',document.get('release',''))
            or document.get('source') != release.BASE+document['release']
            or not isinstance(document.get('images'),list) or len(document['images']) != 2):
        raise RuntimeError('input manifest is not this candidate and official release')
    for image,prefix in zip(document['images'],('dslot-','nibos-'),strict=True):
        name = prefix+document['release'][1:]+'-rg-ds-plus.img.xz'
        if (image.get('name') != name or type(image.get('compressed_bytes')) is not int
                or not 0 < image['compressed_bytes'] <= release.MAX_PACKED
                or type(image.get('raw_bytes')) is not int or not 0 < image['raw_bytes'] < CAPACITY-MIB
                or type(image.get('data_start')) is not int or not image['raw_bytes'] < image['data_start'] <= CAPACITY-2*MIB
                or any(not re.fullmatch('[a-f0-9]{64}',image.get(key,'')) for key in ('compressed_sha256','raw_sha256'))):
            raise RuntimeError('unexpected complete-image input identity')
        path = INPUT/name
        if path.is_symlink() or not path.is_file() or path.stat().st_size != image['compressed_bytes']:
            raise RuntimeError('compressed input changed type or length')
        with path.open('rb') as stream: digest = hashlib.file_digest(stream,'sha256').hexdigest()
        if digest != image['compressed_sha256']: raise RuntimeError('compressed input changed after preparation')
    return document


def validate_result(result,image,case='complete-no-provision'):
    if (not isinstance(result,dict) or result.get('owned_virtual_bytes') != CAPACITY
            or type(result['owned_virtual_bytes']) is not int or result.get('case') != case
            or result.get('source_and_transaction_implementation') != 'product-library'
            or any(result.get(k) is not False for k in ('production_admission_tested','installed_helper_used',
                'physical_reader_qualified','normal_user_consent_qualified'))):
        raise RuntimeError('invalid owned full-image worker scope')
    source = result.get('image',{})
    if (not isinstance(source,dict) or any(type(source.get(k)) is not int for k in ('raw_bytes','minimum_capacity'))
            or source.get('compressed_sha256') != image['compressed_sha256']
            or source.get('raw_sha256') != image['raw_sha256'] or source.get('raw_bytes') != image['raw_bytes']
            or source.get('minimum_capacity') != image['data_start']+MIB):
        raise RuntimeError('prepared source differs from the independent input observation')
    receipt = result.get('receipt')
    if (not isinstance(receipt,dict) or receipt.get('cleanup_completed') is not True
            or type(receipt.get('card_may_be_incomplete')) is not bool
            or receipt.get('outcome') not in ('complete','cancelled','failed')
            or (receipt.get('error') is not None and not isinstance(receipt['error'],str))):
        raise RuntimeError('worker cleanup is unknown; no concurrent detach')
    return receipt


class UnknownWorker(RuntimeError): pass


def transferred_worker(worker,image,fd,case='complete-no-provision'):
    return transferred_command(worker,['--owned-supported-image',str(INPUT/image['name']),
        image['compressed_sha256'],str(image['compressed_bytes']),case],fd)


def transferred_command(worker,arguments,fd):
    """Transfer the only data handle. Timeout never kills a writer or means cleanup."""
    read_gate = write_gate = None
    process = None
    try:
        read_gate,write_gate = os.pipe()
        options = {}
        if sys.platform == 'win32':
            import msvcrt
            handle = msvcrt.get_osfhandle(read_gate)
            startup = subprocess.STARTUPINFO(); startup.lpAttributeList = {'handle_list':[handle]}
            os.set_handle_inheritable(handle,True)
            options['startupinfo'] = startup
        else:
            handle = read_gate
            options['pass_fds'] = (read_gate,)
        environment = {k:v for k,v in os.environ.items() if k != 'NIBOS_RELEASE_API_TOKEN'}
        environment['NIBOS_TEST_PREPARATION_GATE'] = str(handle)
        try:
            process = subprocess.Popen([str(worker),*arguments],stdin=fd,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
                close_fds=True,env=environment,**options)
        finally:
            if sys.platform == 'win32': os.set_handle_inheritable(handle,False)
        os.close(fd); fd = None
        os.close(read_gate); read_gate = None
        os.write(write_gate,b'C'); os.close(write_gate); write_gate = None
        try: out,err = process.communicate(timeout=900)
        except subprocess.TimeoutExpired as error:
            raise UnknownWorker('writer completion unknown; preserve owned media for VM disposal') from error
        if process.returncode or len(out)>16384 or len(err)>65536:
            raise UnknownWorker('writer failed without a qualified receipt: '+err.decode(errors='replace')[-2048:])
        return json.loads(out)
    finally:
        for descriptor in (fd,read_gate,write_gate):
            if descriptor is not None: os.close(descriptor)
        # No kill/retry/automatic detach on an unsettled writer. The attachment
        # has VM-local persistent lifetime so this parent's exit cannot detach it.


def read_digest(fd,count):
    os.lseek(fd,0,os.SEEK_SET)
    digest = hashlib.sha256()
    left = count
    while left:
        data = os.read(fd,min(MIB,left))
        if not data: raise RuntimeError('independent native readback ended early')
        digest.update(data); left -= len(data)
    return digest.hexdigest()


def verify_zero(fd,offset):
    os.lseek(fd,offset,os.SEEK_SET)
    left = MIB
    while left:
        data = os.read(fd,min(MIB,left))
        if not data or data != bytes(len(data)): raise RuntimeError('fresh-data clearing did not survive release')
        left -= len(data)


def boot_span(image):
    prefix=source_prefix(INPUT/image['name'])
    source_data_start(prefix,image['raw_bytes'])  # Includes GPT/table CRCs and ordered labels.
    table=int.from_bytes(prefix[584:592],'little')*512
    entry=prefix[table+128:table+256]
    start=int.from_bytes(entry[32:40],'little')*512
    length=(int.from_bytes(entry[40:48],'little')+1)*512-start
    if length!=128*MIB or start<512 or start+length>image['raw_bytes']:
        raise RuntimeError('unexpected independently observed boot partition span')
    return start,length


def verify_provisioned(fd,image):
    """All non-boot source bytes + independent FAT root file; never mounts/writes."""
    start,length=boot_span(image)
    with lzma.open(INPUT/image['name'],'rb') as source:
        offset=0; expected_hash=hashlib.sha256()
        os.lseek(fd,0,os.SEEK_SET)
        while offset<image['raw_bytes']:
            count=min(MIB,image['raw_bytes']-offset)
            expected=source.read(count)
            actual=bytearray()
            while len(actual)<count:
                data=os.read(fd,count-len(actual))
                if not data: raise RuntimeError('short provisioned image readback')
                actual.extend(data)
            if len(expected)!=count: raise RuntimeError('short independent provisioned-image source')
            expected_hash.update(expected)
            # Boot FAT metadata and the provision file may change. Every byte
            # before/after that exact source partition must remain identical.
            before=max(0,min(count,start-offset))
            after=max(0,min(count,start+length-offset))
            if actual[:before]!=expected[:before] or actual[after:]!=expected[after:]:
                raise RuntimeError('provisioning changed a byte outside the boot partition')
            offset+=count
        if source.read(1) or expected_hash.hexdigest()!=image['raw_sha256']:
            raise RuntimeError('provisioning source identity changed')
    document=tomllib.loads(fat.provision_bytes(fd,start,length).decode('utf-8'))
    expected={'wifi':{'ssid':'nibOS CI network','password':'synthetic-only-password'},
              'ssh':{'authorized_keys':[PUBLIC_KEY]}}
    if document!=expected: raise RuntimeError('independent first-boot settings differ from synthetic inputs')
    verify_zero(fd,image['data_start']); verify_zero(fd,CAPACITY-MIB)
    return {'all_outside_boot_bytes_matched':True,'independent_fat_root_file_matched':True,
            'wifi_name_password_and_ssh_key_matched':True,'fresh_data_markers_cleared':True}


def cleanup_owned(api,handle,physical,expected,backing,identity,folder,attached,settled):
    if not settled:
        raise RuntimeError('writer outcome/cleanup unknown; no concurrent detach or backing deletion')
    if attached:
        if physical()!=expected: raise RuntimeError('owned VHD changed before cleanup')
        status=api['detach'](handle,0,0)
        if status: raise RuntimeError('owned VHD detach failed; status '+str(status))
        if physical() is not None: raise RuntimeError('owned VHD detach was not confirmed')
    elif physical() is not None:
        raise RuntimeError('attachment completion is uncertain; preserve owned backing for VM disposal')
    if not api['close'](handle): raise RuntimeError('owned VHD handle close failed')
    value=backing.lstat()
    if (not stat.S_ISREG(value.st_mode) or getattr(value,'st_file_attributes',0)&0x400 or value.st_nlink!=1
            or (value.st_dev,value.st_ino)!=identity): raise RuntimeError('owned backing file changed; refuse removal')
    backing.unlink(); folder.rmdir()


def probe():
    hosted()
    if (sys.platform != 'win32' or C.sizeof(C.c_void_p) != 8
            or os.environ.get('NIBOS_FULL_IMAGE_APPROVED') != 'true'):
        raise RuntimeError('explicit approved Windows 8 GiB fixture is required')
    shell = C.WinDLL('shell32',use_last_error=True); shell.IsUserAnAdmin.restype=C.c_int
    if not shell.IsUserAnAdmin(): raise RuntimeError('requires the disposable runner administrator; never requests elevation')
    document = inputs()
    worker = ROOT/'tools/full-image-worker/target/release/nibos-owned-full-image-worker.exe'
    if worker.is_symlink() or not worker.is_file(): raise RuntimeError('build the current fixed release worker first')
    if shutil.disk_usage(ROOT/'out').free < CAPACITY+MIB*1024:
        raise RuntimeError('insufficient backing-image headroom for the approved full-size fixture')
    if shutil.disk_usage(tempfile.gettempdir()).free < max(i['compressed_bytes'] for i in document['images'])+MIB*1024:
        raise RuntimeError('insufficient anonymous-source snapshot headroom')
    import msvcrt
    api = media.windows_api()
    folder = Path(tempfile.mkdtemp(prefix='owned-full-image-',dir=ROOT/'out'))
    backing = folder/'owned.vhd'
    handle = media.PTR()
    vendor = media.Guid(0xec984aec,0xa0f9,0x47e9,(C.c_ubyte*8)(0x90,0x1f,0x71,0x41,0x5a,0x66,0x34,0x5b))
    storage = media.StorageType(2,vendor)
    params = media.CreateV1(); params.version=1; params.size=CAPACITY; params.sector=512
    def checked(status,label):
        if status: raise RuntimeError(label+' failed; status '+str(status))
    checked(api['create'](C.byref(storage),str(backing),0x3f0000,None,0,0,C.byref(params),None,C.byref(handle)),'owned VHD creation')
    identity=(backing.stat().st_dev,backing.stat().st_ino)
    attached,settled,failures,observations = False,True,[],[]
    def physical():
        path,length=C.create_unicode_buffer(1024),media.U32(2048)
        status=api['path'](handle,C.byref(length),path)
        if status==55: return None
        checked(status,'owned VHD path query'); media.windows_number(path.value)
        return path.value
    expected=None
    def opened(writable):
        path=physical()
        if path is None or path!=expected: raise RuntimeError('owning VHD no longer names the reviewed native disk')
        flags=0xa0000080 if writable else 0x80
        raw=api['open'](path,0xc0000000 if writable else 0x80000000,0,None,3,flags,None)
        if raw==media.PTR(-1).value: raise RuntimeError('exclusive owned VHD open failed; status '+str(C.get_last_error()))
        try:
            length,capacity,number=media.U32(),media.U64(),(media.U32*3)()
            if (not api['ioctl'](raw,0x7405c,None,0,C.byref(capacity),8,C.byref(length),None)
                    or length.value!=8 or capacity.value!=CAPACITY): raise RuntimeError('opened VHD capacity changed')
            if (not api['ioctl'](raw,0x2d1080,None,0,number,C.sizeof(number),C.byref(length),None)
                    or length.value!=12 or number[0]!=7 or number[1]!=media.windows_number(path)
                    or number[2] not in (0,0xffffffff)): raise RuntimeError('opened VHD is not the whole disk returned by its owner')
            fd=msvcrt.open_osfhandle(raw,(os.O_RDWR if writable else os.O_RDONLY)|os.O_BINARY)
            raw=None
            return fd
        finally:
            if raw is not None: api['close'](raw)
    try:
        attach=media.AttachV1(1,0)
        # NO_DRIVE_LETTER | PERMANENT_LIFETIME: on unknown writer completion,
        # parent exit must not race an implicit detach. The whole VM is disposable.
        checked(api['attach'](handle,None,6,0,C.byref(attach),None),'owned VHD attachment')
        attached=True; expected=physical()
        if expected is None: raise RuntimeError('owned VHD attachment returned no disk')
        for edition,image in enumerate(document['images'],1):
            checkpoint('image_write_start',edition)
            fd=opened(True)
            settled=False
            result=transferred_worker(worker,image,fd)
            receipt=validate_result(result,image)
            settled=True  # Exact worker exited and shared transaction reported release.
            if (receipt.get('outcome')!='complete' or receipt['card_may_be_incomplete']
                    or receipt.get('error') is not None): raise RuntimeError('full-image transaction failed: '+str(receipt.get('error'))[:512])
            checkpoint('image_released',edition)
            reader=opened(False)
            try:
                digest=read_digest(reader,image['raw_bytes'])
                if digest!=image['raw_sha256']: raise RuntimeError('independent all-byte readback disagrees with the source')
                verify_zero(reader,image['data_start']); verify_zero(reader,CAPACITY-MIB)
            finally: os.close(reader)
            observations.append({'image':image['name'],'raw_bytes':image['raw_bytes'],'raw_sha256':digest,
                'native_transaction_completed':True,'independent_all_image_bytes_matched':True,
                'fresh_data_markers_cleared':True,'shared_release_completed':True})
            checkpoint('image_verified',edition)
            checkpoint('provision_write_start',edition)
            fd=opened(True); settled=False
            receipt=validate_result(transferred_worker(worker,image,fd,'complete'),image,'complete')
            settled=True
            if receipt['outcome']!='complete' or receipt['card_may_be_incomplete'] or receipt.get('error') is not None:
                raise RuntimeError('provisioned full-image transaction did not complete')
            checkpoint('provision_released',edition)
            reader=opened(False)
            try: observations[-1]['provisioning']=verify_provisioned(reader,image)
            finally: os.close(reader)
            checkpoint('provision_verified',edition)
        import full_backup_probe
        backup_state={'settled':True}
        try: backup=full_backup_probe.checks(worker,opened,backup_state)
        finally: settled=backup_state['settled']
    except Exception as error: failures.append(error)
    try: cleanup_owned(api,handle,physical,expected,backing,identity,folder,attached,settled)
    except Exception as error: failures.append(error)
    if failures: raise ExceptionGroup('owned full-image transaction or cleanup failed',failures)
    return {'candidate':os.environ.get('GITHUB_SHA'),'release':document['release'],'owned_virtual_bytes':CAPACITY,
        'virtual_disks_created':1,'images':observations,'owned_vhd_detached_and_removed':True,
        'worker_sha256':hashlib.sha256(worker.read_bytes()).hexdigest(),'provisioning_tested':True,
        'backup_tested':True,'backup':backup,'partition_arrival_qualified':False,'production_admission_tested':False,
        'installed_helper_used':False,'physical_reader_qualified':False,'hardware_qualified':False}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    choices=parser.add_mutually_exclusive_group(required=True)
    choices.add_argument('--prepare-official-inputs',action='store_true')
    choices.add_argument('--run-approved-owned-full-image',action='store_true')
    args=parser.parse_args()
    print(json.dumps(prepare() if args.prepare_official_inputs else probe(),sort_keys=True))


if __name__=='__main__': main()
