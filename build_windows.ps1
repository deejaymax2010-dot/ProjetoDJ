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
    $sdkBase = Join-Path $env:TEMP "rustdj_asio_sdk"
    $existingHdr = if (Test-Path $sdkBase) {
        Get-ChildItem -Path $sdkBase -Filter "asiodrivers.h" -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
    } else { $null }

    if (-not $existingHdr) {
        Write-Host "Baixando Steinberg ASIO SDK..." -ForegroundColor Yellow
        $zipPath = Join-Path $env:TEMP "asio_sdk.zip"
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $sdkBase
        New-Item -ItemType Directory -Force -Path $sdkBase | Out-Null
        curl.exe -fsSL "https://www.steinberg.net/asiosdk" -o $zipPath
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [System.IO.Compression.ZipFile]::ExtractToDirectory($zipPath, $sdkBase)
        $existingHdr = Get-ChildItem -Path $sdkBase -Filter "asiodrivers.h" -Recurse | Select-Object -First 1
    }

    if ($existingHdr) {
        $env:CPAL_ASIO_DIR = $existingHdr.Directory.Parent.FullName
        Write-Host "ASIO SDK configurado em CPAL_ASIO_DIR=$($env:CPAL_ASIO_DIR)" -ForegroundColor Green
    } else {
        Write-Warning "Nao foi possivel localizar asiodrivers.h; deixando asio-sys tentar o download padrao."
    }
}

if ($env:CPAL_ASIO_DIR) {
    $sdkFwd = $env:CPAL_ASIO_DIR -replace '\\', '/'
    $includeArg = if ($sdkFwd -match '\s') { "-I`"$sdkFwd`"" } else { "-I$sdkFwd" }
    $env:CC_SHELL_ESCAPED_FLAGS = "1"
    $env:CXXFLAGS = "$includeArg $($env:CXXFLAGS)".Trim()
    $env:BINDGEN_EXTRA_CLANG_ARGS = "$includeArg -D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH $($env:BINDGEN_EXTRA_CLANG_ARGS)".Trim()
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
