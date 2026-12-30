"""Read-only whole-capacity backup checks for an already owned integration disk.

No target discovery or caller paths. Native owner supplies a creation-bound RO
opener and the fixed non-shipped worker. Existing archive/checksum format stays
unchanged. No archive or media is removed on unknown worker completion.
"""
import hashlib
import json
import lzma
import os
from pathlib import Path
import shutil
import stat
import sys

sys.path.insert(0,str(Path(__file__).resolve().parent))
import full_image_probe as full

DIRECTORY=full.ROOT/'out/native-full-image-backup'


def result_scope(value,expected,interrupt):
    if (not isinstance(value,dict) or value.get('kind')!='owned-native-whole-card-backup'
            or value.get('case')!=('interrupted' if interrupt else 'complete')
            or type(value.get('owned_virtual_bytes')) is not int or value['owned_virtual_bytes']!=full.CAPACITY
            or type(value.get('captured_bytes')) is not int or value['captured_bytes']!=(full.MIB if interrupt else full.CAPACITY)
            or value.get('raw_sha256')!=(None if interrupt else expected)
            or value.get('format')!='nibos-card-backup-v1'
            or value.get('archive_published') is not (not interrupt)
            or any(value.get(k) is not True for k in ('source_release_completed','read_only_capability'))
            or any(value.get(k) is not False for k in ('installed_helper_used','production_admission_tested','hardware_qualified'))):
        raise RuntimeError('backup worker scope or source cleanup is not confirmed')


def identity(path):
    value=path.lstat()
    if not stat.S_ISREG(value.st_mode) or getattr(value,'st_file_attributes',0)&0x400 or value.st_nlink!=1:
        raise RuntimeError('backup fixture file is aliased or unsupported')
    return value.st_dev,value.st_ino,value.st_size


def folder_identity(directory):
    value=directory.lstat()
    if not stat.S_ISDIR(value.st_mode) or getattr(value,'st_file_attributes',0)&0x400:
        raise RuntimeError('backup fixture directory is aliased or unsupported')
    return value.st_dev,value.st_ino


def expansion(path,expected_bytes):
    """Separate bounded XZ decoder; rejects excess data, truncation and trailing streams."""
    decoder=lzma.LZMADecompressor(format=lzma.FORMAT_XZ,memlimit=256*full.MIB)
    count,digest=0,hashlib.sha256()
    with path.open('rb') as stream:
        while not decoder.eof:
            data=stream.read(65536) if decoder.needs_input else b''
            if decoder.needs_input and not data: raise RuntimeError('backup XZ stream ended early')
            block=decoder.decompress(data,max_length=full.MIB)
            count+=len(block); digest.update(block)
            if count>expected_bytes: raise RuntimeError('backup exceeds reviewed capacity')
        if decoder.unused_data or stream.read(1): raise RuntimeError('backup has trailing data or another XZ stream')
    if count!=expected_bytes: raise RuntimeError('backup expansion length differs from the card')
    return digest.hexdigest()


def verify_archive(directory,expected):
    original=folder_identity(directory)
    archive=directory/'card.img.xz'; manifest=directory/'card.img.xz.manifest.json'
    if {p.name for p in directory.iterdir()}!={archive.name,manifest.name}:
        raise RuntimeError('backup namespace has missing or unexpected files')
    ids={p:identity(p) for p in (archive,manifest)}
    if not 0<ids[archive][2]<=full.CAPACITY+full.MIB or not 0<ids[manifest][2]<=16384:
        raise RuntimeError('backup archive or manifest is outside its bound')
    document=json.loads(manifest.read_bytes())
    if (not isinstance(document,dict) or set(document)!= {'format','archive','archive_sha256','raw_sha256','raw_bytes'}
            or document['format']!='nibos-card-backup-v1' or document['archive']!=archive.name
            or type(document['raw_bytes']) is not int or document['raw_bytes']!=full.CAPACITY
            or document['raw_sha256']!=expected):
        raise RuntimeError('backup manifest differs from the actual whole card')
    with archive.open('rb') as stream: compressed=hashlib.file_digest(stream,'sha256').hexdigest()
    if compressed!=document['archive_sha256']: raise RuntimeError('backup compressed checksum disagrees')
    if expansion(archive,full.CAPACITY)!=expected: raise RuntimeError('independent backup expansion differs from the card')
    if folder_identity(directory)!=original or any(identity(p)!=value for p,value in ids.items()):
        raise RuntimeError('backup identity changed during independent verification')
    return {'directory':original,'files':ids,'archive_sha256':compressed}


def remove_verified(directory,verification):
    expected=verification['files']
    if (folder_identity(directory)!=verification['directory'] or set(directory.iterdir())!=set(expected)
            or any(identity(p)!=value for p,value in expected.items())):
        raise RuntimeError('owned verified backup changed; refuse deletion')
    for path in expected: path.unlink()
    directory.rmdir()


def checks(worker,opened,state):
    if os.path.lexists(DIRECTORY): raise RuntimeError('preserve an existing backup fixture namespace')
    if shutil.disk_usage(full.ROOT/'out').free<full.CAPACITY+1024*full.MIB:
        raise RuntimeError('whole-card backup needs measured capacity plus 1 GiB free after image writes')
    full.checkpoint('backup_hash_start')
    reader=opened(False)
    try: expected=full.read_digest(reader,full.CAPACITY)
    finally: os.close(reader)
    for interrupt in (False,True):
        full.checkpoint('backup_interrupt_start' if interrupt else 'backup_capture_start')
        fd=opened(False); state['settled']=False
        command='--owned-backup-interrupt' if interrupt else '--owned-backup-complete'
        value=full.transferred_command(worker,[command],fd)
        result_scope(value,expected,interrupt)
        state['settled']=True  # Exact process exited; its actual RO source release completed.
        full.checkpoint('backup_interrupt_released' if interrupt else 'backup_released')
        if interrupt:
            original=folder_identity(DIRECTORY)
            if any(DIRECTORY.iterdir()): raise RuntimeError('interrupted backup left staged or completed output')
            if folder_identity(DIRECTORY)!=original: raise RuntimeError('interrupted backup namespace changed')
            DIRECTORY.rmdir()
        else:
            verification=verify_archive(DIRECTORY,expected)
            remove_verified(DIRECTORY,verification)
            full.checkpoint('backup_verified')
    full.checkpoint('backup_unchanged_check')
    reader=opened(False)
    try:
        if full.read_digest(reader,full.CAPACITY)!=expected: raise RuntimeError('backup changed the owned card bytes')
    finally: os.close(reader)
    full.checkpoint('backup_complete')
    return {'raw_bytes':full.CAPACITY,'raw_sha256':expected,'whole_capacity_capture_and_archive_verified':True,
            'independent_xz_and_manifest_verified':True,'interrupted_after_bytes':full.MIB,
            'interrupted_archive_and_manifest_absent':True,'card_bytes_unchanged':True,
            'owned_backup_files_removed':True,'installed_helper_used':False,'hardware_qualified':False}
