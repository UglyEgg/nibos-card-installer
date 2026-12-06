$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$ns = 'root/Microsoft/Windows/Storage'
$disks = @(Get-CimInstance -Namespace $ns -ClassName MSFT_Disk -OperationTimeoutSec 15 -ErrorAction Stop)
$parts = @(Get-CimInstance -Namespace $ns -ClassName MSFT_Partition -OperationTimeoutSec 15 -ErrorAction Stop)
$volumes = @(Get-CimInstance -Namespace $ns -ClassName MSFT_Volume -OperationTimeoutSec 15 -ErrorAction Stop)
$os = @(Get-CimInstance -ClassName Win32_OperatingSystem -OperationTimeoutSec 15 -ErrorAction Stop)
if ($os.Count -ne 1) { throw 'Cannot identify running operating system' }
$links = @(foreach ($p in $parts) {
    foreach ($v in @(Get-CimAssociatedInstance -InputObject $p -Association MSFT_PartitionToVolume -OperationTimeoutSec 15 -ErrorAction Stop)) {
        [pscustomobject]@{ Partition = $p.ObjectId; Volume = $v.ObjectId }
    }
})
$result = [pscustomobject]@{
    Disks = @($disks | Select-Object ObjectId,Number,IsBoot,IsSystem,BootFromDisk,IsReadOnly)
    Partitions = @($parts | Select-Object ObjectId,DiskNumber,IsBoot,IsSystem,IsReadOnly,AccessPaths)
    Volumes = @(foreach ($v in $volumes) {
        [pscustomobject]@{ ObjectId = $v.ObjectId; DriveLetterCode = [UInt16]$v.DriveLetter }
    })
    Links = $links
    SystemDrive = $os[0].SystemDrive
}
ConvertTo-Json -InputObject $result -Depth 5 -Compress
