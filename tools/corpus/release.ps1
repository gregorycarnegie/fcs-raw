# Checks a release candidate on photographs, which CI's own computers have not, and compares it with
# the last release. Fails if a photo of manifest.tsv is missing or anything is not as expected.
#
# -Baseline is a folder this script wrote for the last release: `-Record` writes one, and compares
# nothing. The folder -Out gets summary.md, which names no file that is not in the manifest and is
# the one to publish; the rest holds names and average colours of every file, and stays here.
param(
    [string] $Corpus = $env:FCS_RAW_CORPUS,
    [string] $Samples = $env:FCS_RAW_SAMPLES,
    [string] $Spectra = $env:FCS_RAW_SPECTRA,
    [string] $Baseline,
    [string] $Out = 'target/release-check',
    [int] $Shards = 6,
    [switch] $Record
)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$manifest = Join-Path $PSScriptRoot 'manifest.tsv'
$timed = Join-Path $root 'tools/libraw/files.txt'

if ($env:FCS_RAW_EVERY) { throw "A release check takes every file: unset FCS_RAW_EVERY" }
foreach ($folder in @{ FCS_RAW_CORPUS = $Corpus; FCS_RAW_SAMPLES = $Samples; FCS_RAW_SPECTRA = $Spectra }.GetEnumerator()) {
    if (!$folder.Value) { throw "$($folder.Key) is not set" }
    if (!(Test-Path $folder.Value -PathType Container)) { throw "$($folder.Key): no folder $($folder.Value)" }
    if (!(Get-ChildItem $folder.Value -Recurse -File | Select-Object -First 1)) { throw "$($folder.Key): $($folder.Value) is empty" }
    Set-Item "env:$($folder.Key)" (Resolve-Path $folder.Value).Path
}
if (!$Record -and !(Test-Path (Join-Path $Baseline 'report.tsv'))) { throw "-Baseline: no report.tsv in '$Baseline'" }
$env:FCS_RAW_RELEASE = '1'
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
# One of an earlier run would pass for this one's if it stops early.
Remove-Item (Join-Path $Out 'summary.md') -ErrorAction Ignore

function Invoke-Checked([string] $what, [scriptblock] $command) {
    & $command
    if ($LASTEXITCODE) { throw "$what failed" }
}

Push-Location $root
try {
    # First and by itself, as it takes a second.
    Invoke-Checked 'The manifest' { cargo nextest run --locked --cargo-profile photos --test corpus the_photos_are }
    Invoke-Checked 'Building the report' { cargo build --locked --release --example report }
    $report = Join-Path $root "target/release/examples/report$(if ($IsWindows) { '.exe' })"

    # What each file gives, some makers side by side: how long it takes then says nothing.
    $makers = Get-ChildItem $env:FCS_RAW_CORPUS -Directory |
        Sort-Object { -(Get-ChildItem $_ -Recurse -File).Count } | ForEach-Object Name
    $parts = Join-Path $Out 'parts'
    New-Item -ItemType Directory -Force $parts | Out-Null
    $threads = [Math]::Max(1, [Math]::Floor([Environment]::ProcessorCount / $Shards))
    $makers | ForEach-Object -ThrottleLimit $Shards -Parallel {
        $env:RAYON_NUM_THREADS = $using:threads
        & $using:report $env:FCS_RAW_CORPUS $_ > (Join-Path $using:parts "$_.tsv")
        if ($LASTEXITCODE) { throw "The report on $_ failed" }
    }
    # That was set for the whole process.
    $env:RAYON_NUM_THREADS = $null
    $makers | ForEach-Object { Get-Content (Join-Path $parts "$_.tsv") } | Set-Content (Join-Path $Out 'report.tsv')

    # Then a few alone, with every thread, for time and memory.
    $start = @{
        FilePath = $report
        ArgumentList = 'time', "`"$env:FCS_RAW_CORPUS`"", "`"$timed`""
        RedirectStandardOutput = Join-Path $Out 'times.tsv'
        NoNewWindow = $true
        PassThru = $true
    }
    $process = Start-Process @start
    $peak = 0
    while (!$process.WaitForExit(50)) {
        $process.Refresh()
        if (!$process.HasExited) { $peak = [Math]::Max($peak, $process.PeakWorkingSet64) }
    }
    if ($process.ExitCode) { throw 'Timing failed' }
    @{
        commit = (git rev-parse HEAD) + $(if (git status --porcelain) { ' and changes' })
        version = (cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json).packages[0].version
        rustc = rustc --version
        system = [Runtime.InteropServices.RuntimeInformation]::OSDescription
        threads = [Environment]::ProcessorCount
        peak_mb = [Math]::Round($peak / 1MB)
    } | ConvertTo-Json | Set-Content (Join-Path $Out 'about.json')
    if ($Record) { return }

    $summary = Join-Path $Out 'summary.md'
    $was = Get-Content (Join-Path $Baseline 'about.json') | ConvertFrom-Json
    $now = Get-Content (Join-Path $Out 'about.json') | ConvertFrom-Json
    $lines = @('# Release check', '', '| | Baseline | Candidate |', '|---|---|---|')
    foreach ($name in 'version', 'commit', 'rustc', 'system', 'threads', 'peak_mb') {
        $lines += "| $name | $($was.$name) | $($now.$name) |"
    }
    # Of each file, how much longer it takes; and the middle one of those.
    $read = { param($folder) $all = @{}; Get-Content (Join-Path $folder 'times.tsv') | ForEach-Object { $f = $_ -split "`t"; $all[$f[0]] = [double[]] $f[1..2] }; $all }
    $old, $new = (& $read $Baseline), (& $read $Out)
    foreach ($step in 0, 1) {
        $ratios = @($new.Keys | Where-Object { $old[$_] } | ForEach-Object { $new[$_][$step] / $old[$_][$step] } | Sort-Object)
        $name = ('Decoding', 'Developing')[$step]
        $middle = $ratios[[Math]::Floor($ratios.Count / 2)]
        $lines += '', ('{0} takes {1:P0} of the time it did (the middle of {2} files; {3:P0} to {4:P0}).' -f $name, $middle, $ratios.Count, $ratios[0], $ratios[-1])
    }
    $lines += '', '## Files', '', 'Times in this table are of files read side by side, and are not for comparing.', ''
    $lines | Set-Content $summary
    & $report (Join-Path $Baseline 'report.tsv') (Join-Path $Out 'report.tsv') $manifest | Add-Content $summary
    if ($LASTEXITCODE) { throw 'Files are not as the manifest says' }

    Invoke-Checked 'The tests on photos' {
        cargo nextest run --locked --cargo-profile photos --no-fail-fast --test corpus --test rawler_parity --lib -E 'binary(corpus) + binary(rawler_parity) + test(charts_come) + test(skin_comes_out)'
    }
    Add-Content $summary "`nThe tests on photos passed: corpus, parity with rawler, colour charts, and skin by its spectra."
    Get-Content $summary
}
finally { Pop-Location }
