# Run from the fork root on Windows. The desktop and hardware checks stay opt-in.
# Delivery order: Control Center, event island, folder glass, notification bridge.
# For release, inspect light and dark backdrops, display handoff, game hiding,
# single notification delivery and clean shutdown before replacing the local build.
[CmdletBinding()]
param([switch]$Render, [switch]$Release)
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    cargo test --locked --workspace -- --skip real_displays_round_trip_their_current_brightness
    if ($LASTEXITCODE) { throw 'Workspace tests failed' }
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
