# SPDX-License-Identifier: AGPL-3.0-or-later

# Reads the plugin's ST 0604 stamps back from a file with FFmpeg's
# trace_headers bitstream filter (its coded bitstream library). Dot-sourced
# by check-ffmpeg.ps1 and sandbox/analyze.ps1.

# The UUIDs of ST 0604's user_data_unregistered SEI (AGENTS.md, "The
# bitstream contract").
$ChronoTVUuids = @{
    h264 = [byte[]][char[]]'MISPmicrosectime'
    hevc = [byte[]](0xa8, 0x68, 0x7d, 0xd4, 0xd7, 0x59, 0x37, 0x58, 0xa5, 0xce, 0xf0, 0x33, 0x8b, 0x65, 0x45, 0xf1)
}

# The stamps in the file's first video stream, in decoding order. Each is a
# hashtable: the payload's bytes (Payload) and, in HEVC, the fields of the
# time_code SEI that follows it.
function Read-ChronoTVStamps([string] $Path, [string] $Codec) {
    $records = [System.Collections.Generic.List[hashtable]]::new()
    $current = $null
    # trace_headers prints every syntax element of every NAL unit, the slices'
    # included, and PowerShell holds each line of it as an error record: a
    # 129 s capture's trace, kept whole, took 59 GB (2026-12-09). So
    # filter_units passes it only the SEI, and the parameter sets, which some
    # SEI messages are read by (H.264's types 6 to 8; HEVC's 32 to 34, and 39,
    # the prefix SEI), and each line is dropped once it's read.
    $types = if ($Codec -eq 'hevc') { '32-34|39' } else { '6-8' }
    & ffmpeg -hide_banner -i $Path -map 0:v:0 -c:v copy -bsf:v "filter_units=pass_types=$types,trace_headers" -f null - 2>&1 | ForEach-Object {
        # Every syntax element trace_headers prints ends in "<bits> = <value>".
        if ("$_" -notmatch '\]\s+\d+\s+(\S+)\s+[01]+\s+=\s+(-?\d+)\s*$') { return }
        $field = $Matches[1]
        $value = [int64]$Matches[2]
        if ($field -eq 'uuid_iso_iec_11578[0]') {
            $current = @{ Uuid = [System.Collections.Generic.List[byte]]::new(); Payload = [System.Collections.Generic.List[byte]]::new() }
            $records.Add($current)
        }
        if (-not $current) { return }
        if ($field -match '^uuid_iso_iec_11578\[') { $current.Uuid.Add([byte]$value) }
        elseif ($field -match '^user_data_payload_byte\[') { $current.Payload.Add([byte]$value) }
        elseif ($field -match '^(counting_type|discontinuity_flag|cnt_dropped_flag|n_frames|seconds_value|minutes_value|hours_value)\[0\]$') {
            $current[$Matches[1]] = $value
        }
    }
    $records | Where-Object { [Linq.Enumerable]::SequenceEqual([byte[]]$_.Uuid.ToArray(), [byte[]]$ChronoTVUuids[$Codec]) }
}

# A stamp's status byte and MISP time, or $null if its payload isn't ST
# 0604's layout: 12 bytes, the status byte, then the time's 8 bytes with
# 0xFF after every two.
function ConvertFrom-ChronoTVPayload($Payload) {
    if ($Payload.Count -ne 12 -or $Payload[3] -ne 0xff -or $Payload[6] -ne 0xff -or $Payload[9] -ne 0xff) { return $null }
    [uint64]$misp = 0
    foreach ($i in 1, 2, 4, 5, 7, 8, 10, 11) { $misp = $misp * 256 + $Payload[$i] }
    @{ Status = [int]$Payload[0]; Misp = $misp }
}
