"""Independent, read-only FAT16/32 root-file observer for owned-image tests.

Not filesystem admission or fsck. It accepts an already-owned descriptor and a
bounded partition span, never opens a device, mounts a filesystem or writes.
"""
import os

LIMIT=1024*1024


class Volume:
    def __init__(self,fd,start,length):
        if type(start) is not int or type(length) is not int or start<0 or start%512 or length<512 or length%512:
            raise ValueError('invalid bounded FAT span')
        self.fd,self.start,self.length=fd,start,length
        boot=self.read(0,512)
        number=lambda offset,size:int.from_bytes(boot[offset:offset+size],'little')
        self.sector,self.spc=number(11,2),boot[13]
        self.reserved,self.copies,self.entries=number(14,2),boot[16],number(17,2)
        self.total=number(19,2) or number(32,4)
        self.fat_sectors=number(22,2) or number(36,4)
        if (boot[510:512]!=b'\x55\xaa' or self.sector not in (512,1024,2048,4096)
                or not self.spc or self.spc>128 or self.spc&(self.spc-1)
                or not self.reserved or self.copies not in (1,2) or not self.fat_sectors
                or not self.total or self.total*self.sector>length or self.entries>4096):
            raise ValueError('invalid bounded FAT geometry')
        self.root_sectors=(self.entries*32+self.sector-1)//self.sector
        self.data_sector=self.reserved+self.copies*self.fat_sectors+self.root_sectors
        self.clusters=(self.total-self.data_sector)//self.spc
        self.kind=16 if 4085<=self.clusters<65525 else 32 if 65525<=self.clusters<0x0ffffff5 else 0
        self.cluster_bytes=self.sector*self.spc
        if (not self.kind or self.cluster_bytes>LIMIT or self.fat_sectors*self.sector//(self.kind//8)<self.clusters+2
                or (self.kind==16 and (not self.entries or not number(22,2)))
                or (self.kind==32 and (self.entries or number(22,2) or number(42,2)!=0 or number(40,2)&0x80))):
            raise ValueError('unsupported or inconsistent FAT layout')
        self.root_cluster=number(44,4) if self.kind==32 else None

    def read(self,offset,count):
        if not 0<=offset<=self.length or not 0<count<=LIMIT or count>self.length-offset:
            raise ValueError('FAT read escapes its bound')
        # Raw Darwin descriptors need sector-aligned I/O. Interpret only the
        # requested bytes after an aligned, still partition-bounded read.
        lo,hi=offset//512*512,(offset+count+511)//512*512
        if hi>self.length: raise ValueError('aligned FAT read escapes its span')
        os.lseek(self.fd,self.start+lo,os.SEEK_SET)
        data=bytearray()
        while len(data)<hi-lo:
            chunk=os.read(self.fd,hi-lo-len(data))
            if not chunk or len(chunk)%512: raise ValueError('short or unaligned FAT read')
            data.extend(chunk)
        return bytes(data[offset-lo:offset-lo+count])

    def next(self,cluster):
        if not 2<=cluster<self.clusters+2: raise ValueError('FAT cluster outside data region')
        values=[]
        for copy in range(self.copies):
            location=(self.reserved+copy*self.fat_sectors)*self.sector+cluster*(self.kind//8)
            value=int.from_bytes(self.read(location,self.kind//8),'little')
            values.append(value&0x0fffffff if self.kind==32 else value)
        if len(set(values))!=1: raise ValueError('FAT copies disagree on the observed chain')
        value=values[0]
        if value >= (0xfff8 if self.kind==16 else 0x0ffffff8): return None
        if not 2<=value<min(self.clusters+2,0xfff0 if self.kind==16 else 0x0ffffff0):
            raise ValueError('free, bad or reserved cluster in observed chain')
        return value

    def chain(self,first,limit):
        seen=set(); cluster=first
        while cluster is not None:
            if cluster in seen or len(seen)>=limit: raise ValueError('cyclic or oversized FAT chain')
            seen.add(cluster)
            following=self.next(cluster)
            offset=(self.data_sector+(cluster-2)*self.spc)*self.sector
            yield self.read(offset,self.cluster_bytes)
            cluster=following

    def root(self):
        if self.kind==16:
            return self.read((self.reserved+self.copies*self.fat_sectors)*self.sector,self.entries*32)
        return b''.join(self.chain(self.root_cluster,LIMIT//self.cluster_bytes))


def long_name(slots,alias):
    if not slots or len(slots)>20 or slots[0][0]!=(0x40|len(slots)):
        raise ValueError('invalid long-file-name sequence')
    checksum=0
    for value in alias: checksum=(((checksum&1)<<7)+(checksum>>1)+value)&0xff
    for index,slot in enumerate(slots):
        ordinal=len(slots)-index | (0x40 if index==0 else 0)
        if slot[0]!=ordinal or slot[11:14]!=bytes([0x0f,0,checksum]) or slot[26:28]!=bytes(2):
            raise ValueError('long-file-name order or alias checksum mismatch')
    encoded=b''.join(slot[1:11]+slot[14:26]+slot[28:32] for slot in reversed(slots))
    units=[encoded[i:i+2] for i in range(0,len(encoded),2)]
    if b'\0\0' in units:
        end=units.index(b'\0\0')
        if any(unit!=b'\xff\xff' for unit in units[end+1:]): raise ValueError('invalid long-name padding')
        units=units[:end]
    if not 1<=len(units)<=255 or b'\xff\xff' in units: raise ValueError('invalid long-name length')
    return b''.join(units).decode('utf-16-le')


def provision_bytes(fd,start,length):
    volume=Volume(fd,start,length)
    directory=volume.root(); slots=[]; found=[]
    for position in range(0,len(directory),32):
        entry=directory[position:position+32]
        if not entry[0]: break
        if entry[0]==0xe5: slots=[]; continue
        if entry[11]==0x0f: slots.append(entry); continue
        alias=entry[:11]
        name=long_name(slots,alias) if slots else (alias[:8].rstrip()+b'.'+alias[8:].rstrip()).decode('ascii')
        slots=[]
        if entry[11]&0x18: continue  # Volume label or directory, never the root file.
        if name.casefold()!='provision.toml': continue
        size=int.from_bytes(entry[28:32],'little')
        cluster=int.from_bytes(entry[26:28],'little')
        if volume.kind==32: cluster|=int.from_bytes(entry[20:22],'little')<<16
        if not 0<size<=16384: raise ValueError('provision file outside its expected bound')
        needed=(size+volume.cluster_bytes-1)//volume.cluster_bytes
        chunks=list(volume.chain(cluster,needed))
        if len(chunks)!=needed: raise ValueError('provision file ended before its directory length')
        found.append(b''.join(chunks)[:size])
    if len(found)!=1: raise ValueError('provision root file missing or duplicated')
    return found[0]
