<p align="center">
  <img src="assets/rustdj_256.png" width="112" height="112" alt="RustDJ Logo" />
</p>

# 🎧 RustDJ

Software de DJ **nativo e ultraleve em Rust**, projetado para rodar com folga em notebooks com **Intel Core i3 e 8 GB de RAM**, reunindo os principais recursos essenciais de cabine sem interfaces pesadas em Electron e com vídeo opcional em janela flutuante leve via `mpv`.

---

## ✨ Recursos Implementados

- **Pitch, Key Lock (`Master Tempo`), Tom & Formant Shift**:
  - Alteração de velocidade/BPM de `±8%`, `±16%` ou `±50%` preservando o tom vocal e instrumental (com opção de desativar para modo Vinil).
  - **Tom (Pitch Shift)** em semitons e **Formant Shift** cepstral em tempo real com crossfade suave sem silêncio ao ativar/desativar, modo **AUTO** e override manual.
- **BPM Automático, Manual & Normalização LUFS**:
  - Leitura de tags de BPM embutidas (`MP3`, `FLAC`, `M4A`, `OGG`, `WAV`, `AIFF`).
  - Análise adaptativa em segundo plano com decimação 4×, priorização da faixa carregada/selecionada e fila protegida contra vídeos e arquivos corrompidos.
  - **Medidor LUFS ao vivo** (BS.1770) e normalização automática opcional.
  - **BPM ao vivo** atualizado com o slider de pitch, **SYNC** com o outro deck, **TAP BPM** e botões **÷2 / ×2**.
- **Vídeo em Tela Limpa (`mpv`)**:
  - Reprodução de vídeos (`.mp4`, `.mkv`, `.avi`, `.mov`, `.webm`, etc.) em janela sem borda/cabeçalho/OSD, com telemetria e seek em tempo real via IPC e fallback de áudio `mpv --ao=pcm`.
- **Pesquisa Instantânea FTS5 & Navegador de HD Assíncrono**:
  - Busca instantânea multi-termo ignorando acentos (`Ctrl+F`, SQLite FTS5 `unicode61 remove_diacritics 2`).
  - Explorador estilo Windows Explorer em thread dedicada com monitoramento incremental (`notify`), arrastar e soltar para decks/playlists e normalização de caminhos Windows (sem prefixo `\\?\` no SQLite e `.m3u8`).
  - Filtros rápidos: **Todas**, **Não tocadas**, **Já tocadas ✓** e **BPM próximo (±8)**.
- **Marcação de Músicas Já Tocadas**:
  - Marcação automática após a faixa tocar no ar, indicador verde `✓` e botão **Nova Sessão**.
- **Playlists e Modo Auto (`Automix`)**:
  - Criar, renomear, excluir, reordenar (`↑`/`↓`), embaralhar e importar/exportar playlists `.m3u` / `.m3u8`.
  - **Modo Auto**: pré-carrega a próxima faixa no deck livre, crossfade suave (`2s` a `16s`), sync de BPM opcional, pula já tocadas, repetição e botão **Mix Agora**.
- **Mixer com PFL Verdadeiro & Driver ASIO Seguro**:
  - **PFL pré-fader real**: pré-escuta no fone mesmo com o fader de volume do canal em `0%`, além de EQ de 3 bandas e ramp suave anti-clique ao pausar.
  - **WASAPI** como padrão seguro na primeira abertura no Windows; suporte nativo a drivers **ASIO** sob demanda (basta clicar em *Atualizar Drivers* ou selecionar ASIO em **⚙ Configurações → Áudio**), evitando inicializar DLLs ASIO de terceiros automaticamente.
  - Roteamento **Estéreo Master**, **Split Mono (Master + Fone)** ou **Multicanal ASIO (Master 1/2 + Fone 3/4)**.
- **Mini Mix Digital (Behringer FLOW 8 & Interfaces ASIO Full-Duplex)**:
  - **1 único driver ASIO compartilhado** (entrada e saída sincronizadas no mesmo *clock*): Decks, Sampler e canais ao vivo da mesa somam-se no mesmo **Master Bus** (`USB OUT 1/2` PA e `USB OUT 3/4` Fone PFL).
  - Na FLOW 8, ative `MENU → USB-MODE → RECORDING` (10 IN × 4 OUT @ 24-bit/48 kHz) e use o botão **Configurar FLOW 8 Automático** em **⚙ Configurações → Áudio**.
  - **Rack FX individual por canal** (DSP puro em Rust sem alocação em tempo real): **HPF**, **Noise Gate**, **EQ paramétrico de 4 bandas** com gráfico da curva ao vivo, **Voz de Telefone / Rádio AM / Megafone**, **Compressor Vocal** (com medidor GR), **Reverb Estéreo** (`Room`/`Hall`/`Plate`/`Arena`), **Delay Estéreo / Ping-Pong** sincronizado ao BPM com **ECHO HOLD**, **Auto-Ducking (Talkover)** e presets de 1 clique.
  - Modos **`INSERT`** (fader físico em `-∞`, voz sai 100% processada sem dobrar) e **`WET ONLY`** (envia apenas a cauda de Reverb/Delay), **Cenas do Show**, proteção anti-loopback bloqueando `USB IN 9/10` e botão **`PANIC FX`**.
- **Sideview (Painel Lateral em 3 Colunas) & Sampler de Carimbos**:
  - Layout com apenas 2 abas principais no topo (**`DJ DECKS`** e **`MINI MIX FLOW 8`**) e painel lateral direito recolhível com 3 abas:
    - **`SAMPLE`**: 4 bancos (`A`/`B`/`C`/`D`) × 8 pads (`2×4` = 32 pads residentes em RAM), modos **`ONE-SHOT` / `HOLD` / `TOGGLE` / `LOOP`**, *Mute Groups*, Auto-Ducking, PFL, *Drag & Drop* (da biblioteca ou do Windows Explorer) e **Editor do Pad** modal com waveform, **Trim IN/OUT** e corte automático de silêncio.
    - **`PLAYLIST`**: gerenciamento rápido de setlist e Automix lado a lado com a biblioteca.
    - **`EFEITOS`**: controles rápidos de FX para **Deck A**, **Deck B** e **Mic FLOW 8** (`LPF ↔ HPF`, Echo/Delay BPM Sync, Reverb, Flanger e Voz de Telefone).

---

## ⚡ Otimizações para Core i3 + 8 GB RAM

1. **Interface em OpenGL (`eframe/glow`)**: inicialização rápida e baixo consumo de RAM sem navegador embutido.
2. **PCM 16-bit em memória com limite seguro**: reduz pela metade o uso de RAM por deck, com cache RAM e teto seguro (~30 min estéreo em 48 kHz por deck).
3. **Análise adaptativa**: pausa automaticamente o lote em segundo plano enquanto um deck carrega ou está em reprodução.
4. **Repintura sob demanda**: uso mínimo de CPU quando pausado/ocioso.

---

## 🎹 Atalhos Padrão (Configuráveis em ⚙ Configurações → Atalhos)

| Tecla | Ação |
| --- | --- |
| `Q` / `P` | Play / Pausa no Deck A / Deck B |
| `W` / `O` | Cue no Deck A / Deck B |
| `E` / `I` | Stop no Deck A / Deck B |
| `R` / `U` | Set Cue no Deck A / Deck B |
| `T` / `Y` | Sync no Deck A / Deck B |
| `A` / `L` | Fone (PFL) no Deck A / Deck B |
| `S` / `K` | Key Lock no Deck A / Deck B |
| `F1`–`F8` | Disparar Pads 1–8 do banco ativo do Sampler (suporta soltar a tecla em modo `HOLD`) |
| `F9` | Parar todos os samples com fade suave (`STOP ALL`) |
| `Shift + T` | Alternar Voz de Telefone no microfone principal da FLOW 8 |
| `Shift + D` | Alternar Auto-Ducking no microfone principal da FLOW 8 |
| `F12` | `PANIC FX` (corta instantaneamente caudas de reverb/delay) |
| `Ctrl + F` | Focar na pesquisa de músicas |
| `F10` / `F11` | Configurações / Tela Cheia |
| *Duplo clique* em Pitch / EQ / Crossfader | Resetar para o padrão (`0%` / `0 dB` / `50%`) |

---

## 🪟 Como Compilar no Windows

### Opção 1: Com suporte ASIO (`build_windows.ps1`)

Pré-requisitos no Windows:
1. [Rust (`rustup`)](https://rustup.rs/) com MSVC Build Tools.
2. **LLVM / libclang** (usado pelo `asio-sys` para gerar bindings do Steinberg ASIO SDK):
   ```powershell
   winget install LLVM.LLVM
   ```
3. Execute no PowerShell dentro da pasta do projeto:
   ```powershell
   .\build_windows.ps1
   ```
   O script compila com `cargo build --release --features asio` e gera `target\release\rustdj.exe`.

> **Dica:** para compilar uma versão somente **WASAPI** (sem precisar do LLVM/ASIO SDK), rode apenas:
> ```powershell
> cargo build --release
> ```

### Opção 2: Gerar `.exe` e instalador na nuvem via GitHub Actions

O arquivo [`.github/workflows/build-windows.yml`](.github/workflows/build-windows.yml) compila automaticamente o `rustdj.exe` com suporte **ASIO**, roda `cargo test --features asio` e `cargo clippy --features asio --all-targets -- -D warnings`, empacota o `mpv.exe` portátil e gera o instalador `RustDJ-Setup-v<versão>.exe`.

---

## 🐧 Como Rodar e Testar no Linux

No Linux, a feature `asio` é opcional (desativada por padrão):

```bash
cargo test
cargo run --release
```
