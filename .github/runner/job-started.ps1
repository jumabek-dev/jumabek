# Windows twin of job-started.sh: see the comments there.
$allowed = ($env:GITHUB_REPOSITORY -ceq "jumabek-dev/jumabek") -and
    (@("push", "workflow_dispatch") -ccontains $env:GITHUB_EVENT_NAME) -and
    (($env:GITHUB_REF -ceq "refs/heads/main") -or ($env:GITHUB_REF -clike "refs/tags/*"))

if ($allowed) {
    Write-Host "runner guard: allowed $env:GITHUB_EVENT_NAME on $env:GITHUB_REF"
    exit 0
}

Write-Host "::error::runner guard: refused $env:GITHUB_EVENT_NAME on $env:GITHUB_REF from $env:GITHUB_REPOSITORY"
Start-Sleep -Seconds 3
# This account can only stop its own workers: one runner per account.
Get-Process -Name "Runner.Worker" -ErrorAction SilentlyContinue | Stop-Process -Force
exit 1
