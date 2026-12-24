# Run from the fork root on Windows. The desktop and hardware checks stay opt-in.
# Delivery order: Control Center, event island, folder glass, notification bridge.
# For release, inspect light and dark backdrops, display handoff, game hiding,
# single notification delivery and clean shutdown before replacing the local build.
[CmdletBinding()]
param([switch]$Render, [switch]$Release, [switch]$NotificationFeed)
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    cargo test --locked --workspace -- --skip real_displays_round_trip_their_current_brightness
    if ($LASTEXITCODE) { throw 'Workspace tests failed' }
    if ($NotificationFeed) {
        # Live, opt-in. Read the initial snapshot and a heartbeat without replaying
        # or printing notifications. This never grants access or changes preferences.
        cargo test --locked -p lucent-core live_baseline_and_heartbeat -- --ignored
        if ($LASTEXITCODE) { throw 'The Windows notification feed is unavailable' }
        # After installation, check the per-user lease without printing any sender ID.
        # Capture a native baseline first. Test one synthetic message and a burst.
        # Expect one primary island, no native duplicate and intact history/actions.
        # Verify that a normal exit leaves Windows in charge. On a test crash expect
        # the same baseline before restart and no replay after listener reconnect.
        $root = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings'
        $marker = 'LucentObsidian.BannerLease.v1'
        $leased = @(Get-ChildItem -LiteralPath $root -Recurse | Where-Object { $_.Property -contains $marker })
        foreach ($sender in $leased) {
            $ownerId = [int]($sender.GetValue($marker) -shr 1)
            $owner = Get-Process -Id $ownerId -ErrorAction SilentlyContinue
            if ($owner.ProcessName -ne 'lucent-obsidian-custom' -or $sender.GetValue('ShowBanner', -1) -ne 0) {
                throw 'Stale or inconsistent banner lease'
            }
        }
        Write-Output "Live banner leases = $($leased.Count)"
    }
    if ($Render) {
        cargo test --locked -p lucent-render --lib -- --ignored --nocapture
        if ($LASTEXITCODE) { throw 'Renderer checks failed' }
    }
    if ($Release) {
        cargo build --locked --release -p lucent-app --bin lucent-obsidian-custom
        if ($LASTEXITCODE) { throw 'Build failed' }
    }
    git diff --check
    if ($LASTEXITCODE) { throw 'Whitespace checks failed' }
} finally {
    Pop-Location
}
