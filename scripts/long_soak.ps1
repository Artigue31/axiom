$exe = "F:\axiom\target\release\axiom.exe"
$example = "F:\axiom\examples\job_pipeline.ax"
$outLog = "F:\axiom\long_soak_stdout.log"
$errLog = "F:\axiom\long_soak_stderr.log"
$sampleLog = "F:\axiom\long_soak_samples.csv"

$proc = Start-Process -FilePath $exe -ArgumentList "run", $example -PassThru `
    -RedirectStandardOutput $outLog -RedirectStandardError $errLog -WindowStyle Hidden

"elapsed_s,threads,ws_mb,handles" | Out-File -FilePath $sampleLog -Encoding utf8

$intervalSeconds = 60
$totalMinutes = 65
$iterations = [math]::Floor(($totalMinutes * 60) / $intervalSeconds)

for ($i = 1; $i -le $iterations; $i++) {
    Start-Sleep -Seconds $intervalSeconds
    try {
        $p = Get-Process -Id $proc.Id -ErrorAction Stop
        $line = "$($i * $intervalSeconds),$($p.Threads.Count),$([math]::Round($p.WorkingSet64/1MB,2)),$($p.HandleCount)"
        $line | Out-File -FilePath $sampleLog -Encoding utf8 -Append
    } catch {
        "$($i * $intervalSeconds),PROCESS_EXITED,," | Out-File -FilePath $sampleLog -Encoding utf8 -Append
        break
    }
}

Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
"soak complete"
