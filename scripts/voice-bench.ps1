# Makes the clips for the voice commands bench (see `voice_bench` in
# src/speech.rs) with the voices Windows can speak in: commands, each with
# what it should do, and everyday talk, where nothing should happen.
#
#   powershell -File scripts\voice-bench.ps1 [-Out data\voice-bench]

param([string]$Out = (Join-Path $PSScriptRoot "..\data\voice-bench"))

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Speech

# The phrases, shared with the checks: what's said, a tab, and what it should do.
$commands = @()
$talk = @()
$part = ""
foreach ($line in [IO.File]::ReadAllLines((Join-Path $PSScriptRoot "..\src\speech\phrases.txt"))) {
    if ($line -eq "" -or $line.StartsWith("#")) { continue }
    if ($line -match '^\[(\w+)\]$') { $part = $Matches[1]; continue }
    if ($part -eq "commands") { $commands += $line }
    if ($part -eq "talk") { $talk += $line }
}

$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$voices = $synth.GetInstalledVoices() |
    Where-Object { $_.Enabled -and $_.VoiceInfo.Culture.Name -like "en-*" } |
    ForEach-Object { $_.VoiceInfo.Name }
if (-not $voices) { throw "No English voices installed (Settings > Time & language > Speech)." }
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000,
    [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
    [System.Speech.AudioFormat.AudioChannel]::Mono)
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Say($dir, $lines) {
    New-Item -ItemType Directory -Force $dir | Out-Null
    # Clips from an earlier run, whose phrases may be gone or numbered anew.
    Get-ChildItem $dir -File | Where-Object { $_.Name -match '^\d{3}-\w+\.(wav|txt)$' } | Remove-Item
    $i = 0
    foreach ($voice in $voices) {
        $synth.SelectVoice($voice)
        $who = $voice.Split(" ")[1]
        foreach ($line in $lines) {
            $i++
            $name = Join-Path $dir ("{0:D3}-{1}" -f $i, $who)
            $synth.SetOutputToWaveFile("$name.wav", $format)
            $synth.Speak($line.Split("`t")[0])
            $synth.SetOutputToNull()
            [IO.File]::WriteAllText("$name.txt", $line, $utf8)
        }
    }
    $i
}

$made = (Say (Join-Path $Out "commands") $commands) + (Say (Join-Path $Out "talk") $talk)
"$made clips in $Out, spoken by $($voices -join ', ')"
