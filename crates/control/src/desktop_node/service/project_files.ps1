# Guest adapter for Windows PowerShell 2 and newer. One immutable script,
# no command interpolation. QGA supplies validated, literal fields on stdin.
$ErrorActionPreference = 'Stop'
function Read-Field {
    $line = [Console]::ReadLine()
    if ($null -eq $line) { exit 11 }
    return [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($line))
}
function Require-Ordinary($entry) {
    $entry.Refresh()
    # Reject junctions, links, hidden/system files and missing entries.
    if (!$entry.Exists -or ([int]$entry.Attributes -band 1030)) { exit 12 }
}
function Entry-Stamp($entry) {
    $n = 0
    if ($entry -is [IO.FileInfo]) { $n = $entry.Length }
    return ('{0}-{1}-{2}' -f $entry.CreationTimeUtc.Ticks,$entry.LastWriteTimeUtc.Ticks,$n)
}
function Require-EmptyTarget($target) {
    if ([IO.File]::Exists($target) -or [IO.Directory]::Exists($target)) { exit 13 }
}
try {
    $signature = [uint32](Read-Field)
    $action = Read-Field
    $relative = Read-Field
    $leaf = Read-Field
    $stamp = Read-Field
    $scratch = Read-Field
    $disks = @(Get-WmiObject -Class Win32_DiskDrive | Where-Object { $_.Signature -eq $signature })
    if ($disks.Count -ne 1) { exit 10 }
    $parts = @($disks[0].GetRelated('Win32_DiskPartition'))
    if ($parts.Count -ne 1 -or $parts[0].StartingOffset -ne 1048576) { exit 10 }
    $volumes = @($parts[0].GetRelated('Win32_LogicalDisk'))
    if ($volumes.Count -ne 1) { exit 10 }
    $vol = $volumes[0]
    $drive = $vol.DeviceID
    if ($drive -cnotmatch '^[A-Z]:$' -or $vol.VolumeName -cne 'GH-Projects' -or $vol.FileSystem -ne 'NTFS') { exit 10 }
    $root = $drive + '\'
    $stage = $root + $scratch
    if ($action -eq 'clean') {
        if ($scratch -cnotmatch '^\.gh-[0-9a-f]{32}\.tmp$') { exit 11 }
        if ([IO.File]::Exists($stage)) {
            Require-Ordinary (New-Object IO.FileInfo($stage))
            [IO.File]::Delete($stage)
        }
        [Console]::WriteLine('ok')
        exit 0
    }
    $folder = $root
    if ($relative.Length -gt 0) {
        foreach ($component in $relative.Split('/')) {
            $folder = [IO.Path]::Combine($folder,$component)
            $current = New-Object IO.DirectoryInfo($folder)
            Require-Ordinary $current
        }
    }
    if ($action -eq 'list') {
        [Console]::WriteLine(('GH1|{0}|{1}|{2}' -f $drive,$vol.Size,$vol.FreeSpace))
        $directory = New-Object IO.DirectoryInfo($folder)
        foreach ($row in $directory.GetFileSystemInfos()) {
            # NTFS directory indexes may cache a previous write time.
            $row.Refresh()
            if (([int]$row.Attributes -band 1030) -or $row.Name.StartsWith('.gh-')) { continue }
            $type = 'd'
            if ($row -is [IO.FileInfo]) { $type = 'f' }
            $encoded = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($row.Name))
            [Console]::WriteLine(('{0}|{1}|{2}' -f $type,(Entry-Stamp $row),$encoded))
        }
        [Console]::WriteLine('end')
        exit 0
    }
    $target = [IO.Path]::Combine($folder,$leaf)
    if ($action -eq 'mkdir') {
        Require-EmptyTarget $target
        [void][IO.Directory]::CreateDirectory($target)
        Require-Ordinary (New-Object IO.DirectoryInfo($target))
    } elseif ($action -eq 'prepare' -or $action -eq 'finish') {
        Require-EmptyTarget $target
        if ($scratch -cnotmatch '^\.gh-[0-9a-f]{32}\.tmp$') { exit 11 }
        if ($action -eq 'prepare') {
            Require-EmptyTarget $stage
            $handle = [IO.File]::Open($stage,'CreateNew','Write','None')
            $handle.Dispose()
            [Console]::WriteLine($drive)
            exit 0
        }
        Require-Ordinary (New-Object IO.FileInfo($stage))
        [IO.File]::Move($stage,$target)
        Require-Ordinary (New-Object IO.FileInfo($target))
    } else {
        if ([IO.Directory]::Exists($target)) { $entry = New-Object IO.DirectoryInfo($target) }
        else { $entry = New-Object IO.FileInfo($target) }
        Require-Ordinary $entry
        if ($stamp -cne (Entry-Stamp $entry) -or $entry.Name -cne $leaf) { exit 12 }
        if ($action -eq 'read') {
            if ($entry -isnot [IO.FileInfo]) { exit 11 }
            [Console]::WriteLine($drive)
            exit 0
        } elseif ($action -eq 'rename') {
            $new = [IO.Path]::Combine($folder,$scratch)
            Require-EmptyTarget $new
            $entry.MoveTo($new)
            Require-Ordinary $entry
        } elseif ($action -eq 'delete') {
            if ($entry -is [IO.DirectoryInfo] -and @($entry.GetFileSystemInfos()).Count -gt 0) { exit 14 }
            $entry.Delete()
            if ([IO.File]::Exists($target) -or [IO.Directory]::Exists($target)) { exit 12 }
        } else { exit 11 }
    }
    [Console]::WriteLine('ok')
} catch { exit 15 }
