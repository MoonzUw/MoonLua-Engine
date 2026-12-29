# MoonLua Launcher

Launcher (eframe/egui, backend glow) da MoonLua Engine. Binário separado: não altera o `Cargo.toml` da engine.

```
cargo run --release --manifest-path launcher/Cargo.toml
```

## Quando o JOGAR aparece

Só com o executável do jogo e os assets oficiais inteiros na pasta (`src/ready.rs`). Antes disso o Início mostra o que falta,
com **INSTALAR** e **REPARAR ASSETS**, ou o progresso. A conferência é feita ao abrir, ao trocar de pasta, depois de instalar
e ao clicar em JOGAR: as músicas e pastas de cada semana, mais a lista `assets/moonlua-assets.txt` que o download grava.
Num projeto com código-fonte o botão aparece sempre.

## Release para Windows (linha de comando)

```
cargo run --release --locked --manifest-path launcher/Cargo.toml -- --package-windows
```

Roda no Linux, a partir da raiz do projeto, sem abrir janela. Precisa de `rustup target add x86_64-pc-windows-gnu` e do
`mingw-w64-gcc`. Usa as mesmas etapas do instalador e monta `dist/MoonLua-Engine-windows-x86_64/`: `moonlua-engine.exe`,
`moonlua-launcher.exe`, `assets/`, `mods/README.md`, `overlays/` (os ajustes de mods de `packaging/overlays/`), `launcher.toml` novo,
scripts `.cmd`, ícones e `SHA256SUMS.txt`.

Os dois pacotes de uma vez (`.zip` do Windows e `.tar.gz` do Linux, em `dist/`): `fish package-release.fish`, na raiz.

| Opção | Efeito |
|---|---|
| `--check` | só verifica os requisitos |
| `--mod <pasta>` | inclui uma pasta de `mods/` (pode repetir); sem ela, nenhum mod vai |
| `--full-pack` | copia também o `funkin.assets` inteiro para `dependencies/` |
| `--fetch-assets` | baixa o `funkin.assets` oficial se a `assets/` do pacote ficar incompleta; reaproveita a do release anterior |
| `--repair` | com `--fetch-assets`, baixa de novo mesmo que esteja completa |
| `--no-assets` | deixa `assets/` vazia, para um pacote público |
| `--out <pasta>` | outro destino (dentro do projeto, só em `dist/`) |
| `--project <pasta>` | raiz do projeto (padrão: a pasta atual) |

* Arquivos ocultos, `.patch`, `.log`, `.bak` e parecidos são filtrados, e a conferência final recusa o pacote se sobrar algum.
* Um release anterior só é trocado depois que o novo passa em tudo; uma pasta que não veio deste comando nunca é apagada.
* Os `.exe` não podem depender de DLLs do MinGW nem conter o caminho da pasta pessoal de quem compilou.
* Os assets do FNF são proprietários: use `--no-assets` para distribuir.

## Assets oficiais (`FunkinCrew/funkin.assets`)

O instalador baixa o pacote do GitHub (cerca de 1,3 GB) e o extrai em `assets/`, com o cliente HTTPS nativo da engine.
Só baixa se faltar algo do tutorial, das semanas 1 a 7, do weekend 1, dos menus ou do Select. O botão **REPARAR ASSETS**
baixa sempre; numa pasta de release ele funciona sem o código-fonte e sem o Rust. Sem janela:

```
moonlua-launcher --fetch-assets <pasta do jogo> [--repair]
```

* **Endereço:** `FUNKIN_ASSETS_URL`, no topo de `src/funkin_assets.rs`. Aceita ramo, tag ou commit. A lista do que precisa
  existir (`WEEKS`, `REQUIRED`) e a do que fica de fora (`SKIP`) vêm logo abaixo.
* O download vai para `.funkin-assets/funkin.assets.zip.part` e só vira `.zip` com resposta 2xx e corpo completo. `assets/`
  só é tocada depois da extração inteira, do CRC e da conferência das semanas. São precisos cerca de 2,6 GB livres.
* Arquivos seus em `assets/` ficam; os do pacote com o mesmo nome são trocados.
* Se o download falhar, a instalação segue com os assets deste computador, com aviso. No `--package-windows` é erro.
* `src/engine_dl.rs` compila `net.rs`, `unzip.rs` e `inflate.rs` direto de `../src/mod_download/`: mudança lá vale aqui.

## Instalador (página "Instalar")

Instala a engine no **Linux** ou no **Windows**. O SO atual é detectado sozinho; o outro pode ser escolhido para
preparar a pasta (build cruzado só se `rustup target` e o linker existirem).

**Release pré-compilada** (há `moonlua-engine[.exe]` e não há `Cargo.toml`, ao lado do launcher ou em `project_dir`): o
instalador pula as etapas 2, 4, 5 e 6 e não precisa do Rust nem de compilador. Copia o jogo, o launcher e
`mods/README.md`, os `overlays/` que ainda não existem no destino, instala os assets, cria scripts e atalho e grava o `launcher.toml`. O `Cargo.toml` só é exigido para
compilar do código-fonte, que tem prioridade quando existe em `project_dir`.

Etapas (progresso na página, log ao vivo no console e em `moonlua-launcher.log`):

1. alvo e caminhos · 2. `rustc`/`cargo` (>= 1.85; procura também em `~/.cargo/bin`) · 3. bibliotecas
   (Linux: compilador C, ALSA, xkbcommon, wayland, X11, Vulkan/GL com dicas de pacote para pacman/apt/dnf;
   Windows: `link.exe`, `vulkan-1.dll`, `d3d12.dll`, `opengl32.dll`)
4. hash dos arquivos protegidos · 5. `cargo build --release --features wgpu-backend --bin moonlua-engine` ·
6. confere o backend wgpu (mesmo binário) · 7. binários · 8. assets
   (`fonts/vcr.ttf`, `preload/images/{charSelect,freeplay}`, opcional `dependencies/<nome>/` com o pacote
   completo) · 9. `moonlua.sh`/`MoonLua.cmd` (jogo completo) + `moonlua-select.sh`/`MoonLua-Select.cmd` (Select em wgpu,
   só com o backend wgpu) + atalho (`.desktop` / `.lnk`) · 10. revalidação.

Layout instalado: `moonlua-engine[.exe]` (um único executável), `assets/…`, `dependencies/<nome>/…`, script de início.
O launcher usa o `launcher.toml` da pasta do jogo, mesmo aberto de `launcher/` ou de `launcher/target/release/`
(`default_config_path`). A pasta do próprio launcher nunca vale como jogo (`installer::has_source`).

**Jogar** abre o jogo completo em winit + wgpu: `wgpu_command`, por padrão `cargo run --release --features wgpu-backend`.
Se a janela ou a GPU não abrirem, a própria engine segue no macroquad. O vídeo se escolhe em Opções:

| Modo (`mode`) | O que envia |
|---|---|
| Automático (`auto`) | nada: a engine escolhe |
| Só Vulkan (`vulkan`) | `WGPU_BACKEND=vulkan` |
| Vulkan ou OpenGL (`fallback`) | `WGPU_BACKEND=vulkan,gl` |
| Compatibilidade (`macroquad`) | `MOONLUA_BACKEND=macroquad` com `macroquad_command` |

A apresentação (`present`) vira `WGPU_PRESENT`; em Automático a engine usa Mailbox no Wayland e Fifo no resto. Um comando do
wgpu sem `--features wgpu-backend` também cai em Compatibilidade, com aviso no Início. Comandos antigos migram sozinhos.

Fora do launcher: `moonlua-engine --select`, `moonlua-select.sh` / `MoonLua-Select.cmd` ou `MOONLUA_SELECT=1` começam no
Select; `moonlua-engine <pasta> [dificuldade]` vai direto à música; `MOONLUA_BACKEND=macroquad` vence tudo.
`MOONLUA_FPS_CAP` limita o ritmo (0 = sem limite).

### Aparência

`src/look.rs` tem as cores, as fontes e as peças; `src/night.rs` pinta a cena do Início. O céu só se anima com o launcher em
primeiro plano e o jogo fechado. Fontes embutidas em `assets/fonts/` (Unbounded e Figtree, licença OFL ao lado).

### Fallbacks automáticos

* o build com `wgpu-backend` falha duas vezes -> compila o jogo sem a feature, instala só ele e o launcher passa para o modo `macroquad`;
* cada item de assets vem da primeira fonte que o tiver (`--pack`, `mods/`, `dependencies/`, `assets/`,
  `~/funkin-assets-partial`); se ainda faltar algo, `require_assets` é desligado e o Select usa a fonte/retângulos embutidos;
* a revalidação roda a mesma checagem de assets do launcher na pasta instalada.

### Arquivos protegidos

O instalador nunca grava em `src/audio.rs`, `src/select_adapter/vfs.rs`, `src/main.rs`, `Cargo.toml` (raiz) nem
`moonz_select/`. Ele confere o hash antes e depois. Instalar dentro da pasta do projeto só com confirmação explícita,
e antes disso os protegidos são copiados para `backup-protegidos-<unix>/`.

O `launcher.toml` é atualizado com cópia anterior em `launcher.toml.bak` (no outro SO, vai para `<destino>/launcher.toml`).

## Idioma / Language / Idioma

O idioma padrão é **inglês** (`language = "en"` em `launcher.toml`). O seletor **PT · EN · ES** fica no topo da janela:
a troca vale na hora, sem reiniciar, e grava só `language` no `launcher.toml` (as outras configurações, mesmo as ainda
não salvas, ficam como estão). Um `launcher.toml` antigo, sem `language`, continua carregando e passa a usar `en`.
Tudo é traduzido: interface, status de GPU/backend, modos, avisos de `WGPU_*`, as 10 etapas do instalador, fallbacks,
erros, console e rodapé. Linhas que já estão no console mantêm o idioma em que foram escritas.

The default language is **English**; the PT / EN / ES selector is in the top bar and applies instantly.
El idioma predeterminado es **inglés**; el selector PT / EN / ES está en la barra superior y se aplica al instante.

## Logo e ícones

* `assets/logo.png` (logo oficial): não é mais embutida; o Início desenha a lua e o nome dela em `src/night.rs`.
* `assets/icon.png` (256x256) é o ícone da janela (`ViewportBuilder::with_icon`) e fica na barra superior.
* `assets/icon.ico` (16 a 256 px) é usado no atalho do Windows.
* A etapa 9 copia `moonlua.png` e `moonlua.ico` para a pasta instalada; o `.desktop` usa `Icon=…/moonlua.png` e o `.lnk`
  usa `IconLocation=…\moonlua.ico`.
* Nenhuma dependência nova: a decodificação usa `eframe::icon_data::from_png_bytes`.
* Limite: o ícone **dentro do `.exe`** do jogo exigiria `build.rs`/recurso do Windows no `Cargo.toml` da engine, que é
  protegido; por isso o ícone é aplicado à janela do launcher e aos atalhos.
