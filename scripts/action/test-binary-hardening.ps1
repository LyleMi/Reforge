param(
    [Parameter(Mandatory = $true)][string]$RepoRoot,
    [Parameter(Mandatory = $true)][string]$TestRoot,
    [Parameter(Mandatory = $true)][string]$PsExe
)

$ErrorActionPreference = "Stop"
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)

function Assert-Condition {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw "Assertion failed: $Message" }
}

$binaryHelper = Join-Path $RepoRoot "scripts\action\binary.ps1"
$archCheck = & $PsExe -NoProfile -ExecutionPolicy Bypass -Command "function Fail-Action([string]`$m) { throw `$m }; . '$binaryHelper'; `$env:PROCESSOR_ARCHITEW6432 = 'ARM64'; Get-WindowsArchitecture"
Assert-Condition ($LASTEXITCODE -eq 0 -and ($archCheck | Out-String).Trim() -eq "arm64") "binary.ps1 Get-WindowsArchitecture failed to detect ARM64: $archCheck"

$python = Get-Command python -ErrorAction SilentlyContinue
if (-not $python) {
    exit 0
}

$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
$listener.Stop()

$authLog = Join-Path $TestRoot "latest-auth.txt"
$redirScript = Join-Path $TestRoot "redir_server.py"
$redirCode = @"
import http.server
import sys

port = int(sys.argv[1])
auth_log = sys.argv[2]

class Handler(http.server.BaseHTTPRequestHandler):
    def _record_and_handle(self):
        auth = self.headers.get("Authorization", "")
        with open(auth_log, "a", encoding="utf-8") as fh:
            fh.write(f"{self.command} {self.path} {auth}\n")
        if self.path == "/LyleMi/Reforge/releases/latest":
            self.send_response(302)
            self.send_header("Location", f"http://127.0.0.1:{port}/LyleMi/Reforge/releases/tag/v0.5.0")
            self.end_headers()
        elif self.path == "/LyleMi/Reforge/releases/tag/v0.5.0":
            self.send_response(200)
            self.end_headers()
            if self.command == "GET":
                self.wfile.write(b"ok")
        else:
            self.send_response(404)
            self.end_headers()
    def do_HEAD(self):
        self._record_and_handle()
    def do_GET(self):
        self._record_and_handle()
    def log_message(self, format, *args):
        pass

http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
"@
[System.IO.File]::WriteAllText($redirScript, $redirCode, $utf8NoBom)
$redirServer = Start-Process $python.Source -ArgumentList $redirScript, "$port", $authLog -PassThru -WindowStyle Hidden
try {
    $deadline = (Get-Date).AddSeconds(15)
    while ($true) {
        $probe = [System.Net.Sockets.TcpClient]::new()
        $ready = $false
        try { $ready = $probe.ConnectAsync("127.0.0.1", $port).Wait(200) -and $probe.Connected } catch {} finally { $probe.Dispose() }
        if ($ready) { break }
        if ((Get-Date) -ge $deadline) { throw "Redirect server failed to start" }
        Start-Sleep -Milliseconds 100
    }

    $resolvedTag = & $PsExe -NoProfile -ExecutionPolicy Bypass -Command "function Fail-Action([string]`$m) { throw `$m }; . '$binaryHelper'; `$env:NO_PROXY = '127.0.0.1,localhost'; `$env:REFORGE_LATEST_VERSION = `$null; `$env:REFORGE_LATEST_URL = 'http://127.0.0.1:$port/LyleMi/Reforge/releases/latest'; `$env:GITHUB_TOKEN = 'test-secret-token'; Resolve-ReleaseTag -RequestedVersion 'latest' -Repository 'LyleMi/Reforge'"
    Assert-Condition ($LASTEXITCODE -eq 0 -and ($resolvedTag | Out-String).Trim() -eq "v0.5.0") "Resolve-ReleaseTag redirect failed: $resolvedTag"
    $authContent = Get-Content -LiteralPath $authLog -Raw
    Assert-Condition ($authContent.Contains("Bearer test-secret-token")) "Expected Authorization header with GITHUB_TOKEN in redirect request: $authContent"
} finally {
    if ($redirServer -and -not $redirServer.HasExited) {
        Stop-Process -Id $redirServer.Id -Force -ErrorAction SilentlyContinue
        try { $redirServer.WaitForExit(3000) | Out-Null } catch {}
    }
}
exit 0
