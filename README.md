# 🎧 RustDJ

Software de DJ **nativo e ultraleve em Rust**, projetado para rodar com folga em notebooks com **Intel Core i3 e 8 GB de RAM**, reunindo os principais recursos do VirtualDJ sem o peso de vídeo, Stems de IA ou interfaces pesadas em Electron.

---

## ✨ Recursos Implementados

- **Pitch sem alterar o timbre (`Key Lock / Master Tempo`)**: alteração de velocidade/BPM de `±8%`, `±16%` ou `±50%` preservando o tom vocal e instrumental (com opção de desativar para modo Vinil).
- **BPM Automático e Manual**:
  - Leitura de tags de BPM embutidas (`MP3`, `FLAC`, `M4A`, `OGG`, `WAV`).
  - Análise automática em segundo plano (`1 thread` dedicada para não sobrecarregar o Core i3) salva em SQLite.
  - **BPM ao vivo** atualizado com o slider de pitch, **SYNC** com o outro deck, **TAP BPM** e botões **÷2 / ×2**.
- **Pesquisa Instantânea e Biblioteca SQLite**:
  - Busca instantânea multi-termo (`Ctrl+F`) por título, artista, álbum, nome do arquivo ou pasta.
  - Filtros rápidos: **Todas**, **Não tocadas**, **Já tocadas ✓** e **BPM próximo (±8)**.
- **Marcação de Músicas Já Tocadas**:
  - Marcação automática após a faixa tocar no ar (crossfader/volume audível por ~20s ou 35% da faixa).
  - Indicador visual verde `✓` na biblioteca, playlists e deck carregado, além de clique manual para marcar/desmarcar e botão **Nova Sessão**.
- **Playlists e Modo Auto (`Automix`)**:
  - Criar, renomear, excluir, reordenar (`↑`/`↓`), embaralhar e importar/exportar playlists `.m3u` / `.m3u8`.
  - **Modo Auto**: pré-carrega a próxima faixa no deck livre, realiza crossfade suave (`2s` a `16s`), sincroniza BPM opcionalmente (retornando suavemente para `0%` após a transição), pula músicas já tocadas, suporta repetição e botão **Mix Agora**.
- **Driver ASIO & Baixa Latência**:
  - Reconhecimento nativo de drivers **ASIO** no Windows via `cpal` (`asio`), além de fallback automático para **WASAPI** (Windows) / **ALSA** (Linux).
  - Seletor de taxa (`44100 Hz` / `48000 Hz`), tamanho de buffer (`64` a `1024` amostras), rescan de drivers e roteamento **Estéreo Master**, **Split Mono (Master + Fone)** ou **Multicanal ASIO (Master 1/2 + Fone 3/4)**.

---

## ⚡ Otimizações para Core i3 + 8 GB RAM

1. **Interface em OpenGL (`eframe/glow`)**: inicialização rápida (~150 ms) e consumo mínimo de RAM sem navegador embutido.
2. **PCM 16-bit em memória**: reduz pela metade o uso de RAM das faixas carregadas nos decks (~40 MB por música de 4 min).
3. **Análise em 1 thread**: mantém os demais núcleos do Core i3 livres para o callback de áudio ASIO e interface.
4. **Repintura sob demanda**: quando pausado/ocioso, a interface reduz o uso de CPU para ~0%.

---

## 🎹 Atalhos de Teclado

| Tecla | Ação |
| --- | --- |
| `Q` | Play / Pausa no Deck A |
| `W` | Cue no Deck A |
| `P` | Play / Pausa no Deck B |
| `O` | Cue no Deck B |
| `Ctrl + F` | Focar na pesquisa de músicas |
| *Duplo clique* em Pitch / EQ / Crossfader | Resetar para o padrão (`0%` / `0 dB` / `50%`) |

---

## 🪟 Como Compilar no Windows com Suporte ASIO

### Opção 1: Direto no Windows (`build_windows.ps1`)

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
   O executável final será gerado em `target\release\rustdj.exe` (sem depender de DLLs extras!).

> **Dica:** se ainda não tiver driver ASIO instalado para sua placa onboard no Windows, instale o **ASIO4ALL** ou o driver ASIO oficial da sua controladora/interface USB e clique em **⚙ Áudio / ASIO → Atualizar Drivers**.
>
> Caso queira compilar uma versão somente **WASAPI** (sem precisar do LLVM), rode:
> ```powershell
> cargo build --release --no-default-features
> ```

### Opção 2: Gerar `.exe` na nuvem via GitHub Actions

O arquivo [`.github/workflows/build-windows.yml`](.github/workflows/build-windows.yml) compila automaticamente o `rustdj.exe` com suporte **ASIO** no Windows (`windows-latest`) e disponibiliza o executável pronto na aba **Actions → Artifacts** do repositório.

---

## 🐧 Como Rodar e Testar no Linux

```bash
cargo test
cargo run --release
```
