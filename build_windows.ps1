$ErrorActionPreference = "Stop"

Write-Host "=== RustDJ - Compilacao Windows com suporte ASIO ===" -ForegroundColor Cyan

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "Rust/Cargo nao encontrado. Instale via https://rustup.rs"
    exit 1
}

# asio-sys usa bindgen (libclang) para gerar bindings do Steinberg ASIO SDK.
if (-not $env:LIBCLANG_PATH) {
    $llvmCandidates = @(
        "C:\Program Files\LLVM\bin",
        "C:\Program Files (x86)\LLVM\bin"
    )
    foreach ($candidate in $llvmCandidates) {
        if (Test-Path (Join-Path $candidate "libclang.dll")) {
            $env:LIBCLANG_PATH = $candidate
            Write-Host "LIBCLANG_PATH detectado em: $candidate" -ForegroundColor Green
            break
        }
    }
}

if (-not $env:LIBCLANG_PATH) {
    Write-Warning "LIBCLANG_PATH nao encontrado! Para compilar com ASIO, instale LLVM (winget install LLVM.LLVM)."
    Write-Warning "Alternativa sem ASIO (apenas WASAPI): cargo build --release --no-default-features"
    exit 1
}

if ($env:CPAL_ASIO_DIR) {
    Write-Host "Usando ASIO SDK local em CPAL_ASIO_DIR=$($env:CPAL_ASIO_DIR)" -ForegroundColor Green
} else {
    Write-Host "CPAL_ASIO_DIR nao definido: o asio-sys baixara automaticamente o Steinberg ASIO SDK durante o build." -ForegroundColor Yellow
}

Write-Host "Compilando rustdj.exe (--release --features asio)..." -ForegroundColor Cyan
cargo build --release --features asio

$exePath = Join-Path $PSScriptRoot "target\release\rustdj.exe"
if (Test-Path $exePath) {
    $sizeMB = [math]::Round((Get-Item $exePath).Length / 1MB, 2)
    Write-Host ""
    Write-Host "SUCESSO! Executavel gerado em:" -ForegroundColor Green
    Write-Host "  $exePath ($sizeMB MB)" -ForegroundColor White
    Write-Host ""
    Write-Host "Para compilar uma versao sem ASIO (apenas WASAPI), use:" -ForegroundColor DarkGray
    Write-Host "  cargo build --release --no-default-features" -ForegroundColor DarkGray
} else {
    Write-Error "Build terminou mas rustdj.exe nao foi encontrado em $exePath"
    exit 1
}
