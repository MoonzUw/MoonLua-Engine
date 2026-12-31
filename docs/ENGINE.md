# MoonLua Engine

Núcleo de uma engine nativa de Friday Night Funkin' em Rust (macroquad + kira).

Versão atual: **v0.1.7-alpha** (a que o jogo mostra; vem de `VERSION`, em `src/lib.rs`, e não do `Cargo.toml`).

## Rodar

```sh
cargo run --release                                   # jogo completo: Title -> MainMenu -> Story/Freeplay/Online/Skins/Mods/Options -> Gameplay -> Resultados
cargo run --release --features wgpu-backend           # o mesmo jogo completo em winit + wgpu (Wayland nativo; recomendado)
cargo run --release --features wgpu-backend -- --select   # começa no Character Select (ou MOONLUA_SELECT=1)
cargo run --release -- assets/songs/bopeebo           # direto no gameplay (<musica>.json, Inst.ogg, Voices.ogg)
cargo run --release -- assets/songs/bopeebo hard      # usa bopeebo-hard.json
cargo run --release -- caminho/para/chart.json        # chart direto (áudio da mesma pasta)
cargo test
```

Também procura o chart no layout da Psych: `assets/data/<musica>/<musica>.json`
com o áudio em `assets/songs/<musica>/`.

E no da Codename Engine: `songs/<musica>/charts/<dif>.json` (variantes em `charts/<variante>/<dif>.json`,
dificuldade `<variante>-<dif>`), `meta.json`, `events.json` e o áudio em `songs/<musica>/song/`
(`Inst.ogg`, `Voices.ogg`; só `.ogg`).

Com `--features wgpu-backend` o jogo abre no wgpu, com ou sem argumentos; se a janela ou a GPU não abrirem, segue no
macroquad. Sem a feature, é sempre o macroquad. A linha `[tela] backend: …` do log diz o que valeu.

- `MOONLUA_BACKEND=macroquad`: força o macroquad (vence tudo, inclusive `--select`).
- `WGPU_PRESENT=fifo|mailbox|immediate`: modo de apresentação. Padrão: `mailbox` em janela Wayland, `fifo` no resto e onde
  a placa não tiver o pedido.

Detalhes do launcher: `launcher/README.md`.

Linux: precisa de `libasound2-dev` e `pkg-config` para o kira (cpal/ALSA).

## Controles

- Menus: setas/WASD navegam, Enter/Espaço confirma, Esc/Backspace volta
  (Esc no Title fecha o jogo; na abertura, Enter e Esc só a pulam). No Freeplay: esquerda/direita troca a
  dificuldade (Easy/Normal/Hard) e F5 relê `assets/songs/`.
- Gameplay: A/S/W/D ou setas, Esc (ou Backspace) ou Enter pausa, R reinicia, F1 debug, F11 tela cheia.
- Pausa: Continuar, Recomeçar, Dificuldade, Opções, Modo Treino (a vida nunca zera e a partida não vale recorde) e Sair, que volta para a tela de
  onde a música saiu. A cena, o áudio e os scripts ficam parados por trás. Shift + Cima/Baixo muda o atraso das notas (1 ms) em qualquer linha. O que
  se muda em Opções vale ao continuar, menos as regras da partida (mecânicas, notas especiais, ganho e perda de vida), que valem quando a música abre
  de novo. A dificuldade fica trancada no Story Mode e em músicas de uma só. No Online não há pausa.
- Story Mode: cima/baixo escolhe a semana (`data/levels/*.json`),
  esquerda/direita a dificuldade, Enter joga a semana inteira em sequência.
  Músicas sem pasta em `assets/songs/` são puladas (aparecem em cinza); sem
  nenhuma, a semana fica trancada. A soma dos pontos vira o recorde da semana.
  Q e E trocam o personagem, só nas semanas de um mod que traz dois ou mais para escolher: mudam as músicas (o mix dele), os personagens da
  faixa, a cor e o título, e cada um tem o recorde dele. Vídeo ou cena antes da contagem: Enter passa a fala, Esc pula tudo; num vídeo, os dois pulam.
- Skins: Boyfriend, Girlfriend, oponente e setas, com prévia; Enter veste. Lê os mods de skin do Psych Online como vêm (detalhes em `mods/README.md`)
- Adesivos do V-Slice cobrem a passagem entre os menus e as músicas; Options → Aparência → Adesivos escolhe o pacote ou desliga
- Mods (logo acima de Options): Enter ativa/desativa, esquerda/direita muda a
  prioridade; Delete apaga o mod do disco (pergunta antes; os recordes ficam); o selo mostra a engine de cada mod
  (detalhes em `mods/README.md`)
- Baixar mods do GameBanana, inclusive os que são um executável (só os assets são usados): Tab no menu de Mods. Mirrors do MediaFire são baixados direto; os outros abrem no navegador
- Online: criar e buscar salas, amigos, convites e a partida Rival (os dois tocam a mesma música, com o placar do outro na
  tela; sem pausa nem Game Over, e Esc duas vezes desiste). Versus em tempo real ainda não existe.
  No `settings.json`: `"online": { "enabled": true, "server": "", "share_identity": false, "local_fallback": false }`.
  `server` vazio usa o servidor oficial (`DEFAULT_SERVER` em `src/online/mod.rs`); `"https://..."` usa
  outro; `"enabled": false` desativa. Sem servidor ou sem rede, o resto do jogo segue normal. Para testar neste computador:
  `cargo run --example online_server` e `"local_fallback": true` (usa `http://127.0.0.1:8787` quando o oficial não responde)
  Para hospedar: `cargo build --release --locked --example online_server`; as variáveis de ambiente estão no começo de
  `examples/online_server.rs`
- Options: seis categorias (Controlos, Jogo, Aparência, Idioma, Outras e Opções de Depuração). Enter abre,
  esquerda/direita/Enter mudam o valor, Esc volta às categorias e, de novo, salva e sai. O jogo abre em inglês; o idioma (português ou inglês) vale para
  todas as telas; só o modo online e os motivos de erro dos downloads continuam em português. Idioma > Diálogos é outra escolha: as falas dos mods no
  original (padrão) ou em português, pela tradução do mod ou de `translations/pt-BR/` (formato em `mods/README.md`).

As opções e os recordes ficam em `~/.config/moonlua-engine/settings.json` e
`scores.json` (Windows: `%APPDATA%\moonlua-engine\`; `MOONLUA_CONFIG_DIR` troca a pasta; a pasta antiga `luaengine` continua sendo lida se ainda existir).
Os recordes são guardados por mod, música e dificuldade; apagar um mod não apaga os dele, e outra versão dele (`v2.0.1` → `v2.1`,
ou a pasta com outro nome) os encontra. `session.json` lembra a última
música, dificuldade e filtro do Select. Cada arquivo tem duas cópias anteriores (`.bak`, `.bak2`), usadas se ele estragar.

## Ferramentas (na raiz do jogo)

- `cargo run --release --example overlay_tool -- list`: cópias dos ajustes de mods em `overlays/` (`save`, `export`, `import`, `restore`).
- `cargo run --release --example net_diag -- <link>`: um mirror do MediaFire passo a passo. No jogo, `MOONLUA_NET_DEBUG=1` grava o
  mesmo em `logs/mediafire.log`, na pasta de configuração, sem cookies, chaves nem o link assinado.
- `cargo run --release --example dialogue_pack -- mods/<mod> translations/pt-BR/<mod>.json`: um pacote com as falas do mod à espera da tradução.
- `cargo run --release --example clean_temp`: lista as sobras de transferências em `target/` e `mods/.staging/`; `-- --apply` apaga.

## Assets oficiais do FNF v0.8 (já suportados)

O jogo lê direto o layout do `funkin.assets` (v0.8). Arquivos usados hoje:

| O quê | Arquivos |
|-------|----------|
| Título | `preload/images/gfDanceTitle.{png,xml}`, `logoBumpin.{png,xml}`, `title-screen-text/` (atlas do Animate) |
| Menu | `preload/images/menuBG.png`, `menuBGMagenta.png`, `menuDesat.png`, `mainmenu/{storymode,freeplay,options}.{png,xml}`, `alphabet.{png,xml}` |
| Áudio do menu | `preload/music/freakyMenu/freakyMenu.ogg` (+ `-metadata.json` com o BPM), `preload/sounds/{scrollMenu,confirmMenu,cancelMenu}.ogg` |
| Ícones de vida | `preload/images/icons/icon-<id>.png` (150x150 por quadro: normal e, se houver, perdendo; `icon-face` como reserva) |
| Personagens | `preload/data/characters/{bf,gf,dad}.json` + `shared/images/characters/{bf,gf,dad}/` (atlas do Animate); `shared/images/characters/BOYFRIEND.{png,xml}` como reserva em Sparrow |
| Palco | `preload/data/stages/mainStage.json` + `shared/images/stage{back,front,curtains}.png` |
| Música | `preload/data/songs/bopeebo/bopeebo-{chart,metadata}.json` + `songs/bopeebo/{Inst,Voices-bf,Voices-dad}.ogg` |

| Semana 2 | `preload/data/stages/spookyMansion.json` + `week2/images/halloween_bg/` (atlas do Animate, relâmpago), `week2/sounds/thunder_{1,2}.ogg`; personagens `spooky` (Sparrow `SpookyKids`) e `monster` (atlas); músicas `spookeez`, `south`, `monster` |
| Semana 3 | `preload/data/stages/phillyTrain.json` + `week3/images/philly/*.png`, `week3/sounds/train_passes.ogg`; personagem `pico` (atlas); músicas `pico`, `philly-nice`, `blammed` |
| Freeplay | `preload/data/levels/week*.json` (ordem e nome das semanas) |
| Tutorial, semanas 4 a 7 e weekend 1 | Lidas direto do `funkin.assets` completo em `dependencies/<nome>/` (veja abaixo), sem copiar nada para `assets/` |

### Tutorial, semanas 4 a 7 e weekend 1

Com o `funkin.assets` inteiro ligado em `dependencies/`, o jogo mostra o Tutorial (no topo da lista; a GF é a
oponente, em `mainStage`), as semanas 4 (`limoRide`), 5 (`mallXmas`,
`mallEvil`), 6 (`school`, `schoolEvil`), 7 (`tankmanBattlefield`: Ugh, Guns e Stress) e o weekend 1 (`phillyStreets`,
`phillyBlazin`: Darnell, Lit Up, 2hot e Blazin') no Story e no Freeplay, com os mixes do Pico, os do Boyfriend e os dos
mods:

```sh
mkdir -p dependencies && ln -s ~/funkin-assets-partial dependencies/funkin-assets
```

- Ordem de busca: mods (na ordem do menu de mods, gravada em `mods.json`) → `assets/` → `dependencies/`. Os remendos
  `_merge/` dos mods valem para semanas (`data/levels`), metadata, cenários, personagens, `data/notestyles`,
  `data/players` e os estilos do Freeplay. O arquivo de um mod vence o do jogo mesmo com maiúsculas trocadas no nome.
- Só essas semanas são expostas; as outras do pacote não aparecem. A lista é
  `assets::DEPENDENCY_WEEKS`. Personagens, cenários e imagens do pacote servem a qualquer música que os peça.
- Cada música ou mix aparece só para o personagem dono dele (`ownedChars`); se o dono não está na grade, para quem tem
  `showUnownedChars` (o Boyfriend). Em Darnell e Lit Up a música comum é do Pico e o Boyfriend abre o mix dele; 2hot e
  Blazin' são só do Pico.
- `FocusCamera`: o alvo pode vir como texto (`"1"`, em Lit Up) e o `x`/`y` do evento desloca a câmera.
- Cenários do v0.8: props e personagens por `zIndex`, `scale`/`alpha`/`angle`/`scroll` por personagem, `danceEvery`,
  `isPixel` e atlas `packer` (`.txt`). `noteStyle` da música (`pixel` na semana 6) troca as setas só nela.
- Nas músicas do jogo, não há suporte ao que o V-Slice faz em script (`.hxc`) durante a música (nas de um mod há, abaixo): mecânicas, shaders, a caixa de som da Nene e a dos
  mods, a névoa do `limoRideErect` e, na semana 7, o tanque andando no fundo, os soldados correndo, os tiros do Pico e do
  Otis nas caixas de som e as notas `ugh`/`hehPrettyGood` do Tankman. No weekend 1: chuva, névoa, carros e semáforo, os
  raios e a luta de Blazin' (os dois ficam parados), as latas e tiros de 2hot e as cutscenes.

Exceção: do script do cenário são lidos, sem executar, os valores fixos de cor (`AdjustColorShader`), `blend`, `alpha`,
`color` e zoom (`src/stage_look.rs`). O que depende de condição, conta ou tempo é ignorado e vale o JSON.
Do script da música (`src/song_fx.rs`): câmera que balança, receptoras em onda ou girando num evento, tremor ao acertar uma nota e
Girlfriend ou props que sobem e descem. As conversas (`data/dialogue/`, `src/dialogue.rs`) tocam antes e depois da música, quando o
script as abre com `startConversation`: Enter passa a frase, R pula tudo, Esc sai. Música do V-Slice sem `girlfriend` toca sem ela.
Cenas que o script monta com `Sequence` (`src/cutscene/`), antes da contagem e depois da última nota, rodam no Story Mode com as falas, a câmera, os
sons e os sprites do mod: só essas partes do script são executadas, com limite de contas, e os detalhes estão em `mods/README.md`.
Numa música de mod, o script dela e o do cenário também rodam **durante** a música (`src/cutscene/live.rs`): medidores, tela escura, setas escondidas, barra de vida,
props e os shaders que a engine sabe imitar. `src/week_order.rs` põe a semana de um mod no lugar que ele pede. Detalhes e limites em `mods/README.md`.
O evento `SetTargetBopSpeed` muda de quantos em quantos beats um personagem ou prop dança.

Comportamentos de stage (`src/stage_script.rs`): carro passando na semana 4 (e a estrela cadente na versão
Erect); relâmpago aleatório na semana 2 (som, animação do fundo, BF/GF assustados) e, na semana 3, janelas
trocando de cor a cada 4 beats e o trem passando (GF com `hairBlow`/`hairFall`).
O evento `ZoomCamera` dos charts também é seguido.

Para adicionar mais músicas da v0.8: copie `preload/data/songs/<musica>/` e
`songs/<musica>/` (os `.ogg`), além dos personagens/palco que ela usa.

Os assets do FNF são proprietários (veja `assets/FUNKIN-ASSETS-LICENSE.md`) e
estão no `.gitignore`: não os publique. `tests/real_assets.rs` valida esses
arquivos quando eles existem e é pulado quando não existem.

## Assets do menu (opcionais)

Procurados em `assets/`, `assets/preload/` e `assets/shared/` (layouts do FNF
base e da Psych). Tudo que faltar vira um visual de fallback, e sem `.ogg` o
beat do menu segue um relógio de parede a 102 BPM.

| Tela | Arquivos |
|------|----------|
| Title | `images/logoBumpin.{png,xml}`, `images/gfDanceTitle.{png,xml}`, `images/titleEnter.{png,xml}` |
| Botão MODS | `images/mainmenu/mods.{png,xml}` (ou `menu_mods`); senão montado com as letras de `mainmenu/storymode`; senão `images/alphabet` |
| MainMenu | `images/menuBG.png`, `images/menuDesat.png`, `images/mainmenu/menu_{story_mode,freeplay,options}.{png,xml}` (ou `images/FNF_main_menu_assets.{png,xml}`) |
| Freeplay | `images/menuDesat.png`; músicas = subpastas de `assets/songs/` |
| Title (abertura) | `images/moonlua_logo.png` ("made with"), `images/newgrounds_logo_animated.png` (do FNF: quadros de 600 px lado a lado) ou `newgrounds_logo.png`, e `data/introText.txt` (linhas `parte1--parte2`) |
| Title (tela MoonLua) | `images/title_logo_nobf.png`: o logotipo sem o Boyfriend |
| Texto | `images/alphabet.{png,xml}` (letras `"A bold0000"`...) |
| GF dos menus | `images/gfDanceTitle.{png,xml}`, senão `images/characters/GF_assets.{png,xml}` |
| Música do Character Select | `music/stayFunky/stayFunky.ogg`, com `stayFunky-intro.ogg` antes, uma vez; sem ela, continua a dos menus |
| Sons | `sounds/scrollMenu.ogg`, `sounds/confirmMenu.ogg`, `sounds/cancelMenu.ogg`, `music/freakyMenu.ogg` |

Os dois logotipos da MoonLua vêm dentro do executável (`src/branding/*.png`, fundo transparente). Para trocar um sem recompilar, ponha outro
PNG com o mesmo nome em `assets/images/` (ou em `images/` de um mod): ele vence o de dentro. Qualquer tamanho serve; a tela o ajusta.

**Tela de título** (Options → Aparência): **MOONLUA ENGINE**, o padrão, é a GF na caixa de som com o logotipo da engine; **CLÁSSICA** é a mesma tela com
o do Friday Night Funkin' (`logoBumpin`), ou a tela de título de um mod que tenha a sua. Fica em `title_screen` no `settings.json` (`moonlua` ou `classic`).

Os `.xml` são Sparrow v2 (`SubTexture` com `name`, `x`, `y`, `width`,
`height` e, quando houver, `frameX`, `frameY`, `frameWidth`, `frameHeight`,
`rotated`).

## Cenário e personagens

A partida monta a cena a partir do chart (`player1`, `player2`, `gfVersion`,
`stage`; padrões `bf`, `dad`, `gf`, `stage`):

- `characters/<nome>.json` no formato da Psych Engine (`image`, `scale`,
  `flip_x`, `position`, `camera_position`, `sing_duration`, `animations` com
  `anim`/`name`/`fps`/`loop`/`indices`/`offsets`). Sem JSON, `bf`, `gf` e `dad`
  usam definições embutidas do FNF base (`images/characters/BOYFRIEND`,
  `GF_assets`, `DADDY_DEAREST`).
- `stages/<nome>.json` no formato da Psych (`defaultZoom`, posições,
  `camera_*`) com o campo extra `layers` (`image`, `x`, `y`, `scroll`,
  `scale`, `alpha`, `flip_x`, `front`). O stage embutido `stage` é a semana 1
  (`images/stageback`, `stagefront`, `stagecurtains`).
- Sem imagens, o BF e o cenário viram desenhos geométricos (a GF não aparece) que reagem
  às mesmas animações (idle/dance, sing, miss com tinta roxa, GF triste).
- A câmera segue quem canta (`mustHitSection`) com o lerp do FNF e dá o
  "bump" de zoom (jogo +0.015, HUD +0.03) a cada 4 beats.

## Character Select + Freeplay (V-Slice, `moonz_select`)

Os assets são procurados no overlay `mods/*/` → `dependencies/*/` → `assets/`. Em cada
raiz valem `<raiz>/`, `<raiz>/preload/` e `<raiz>/shared/` (o layout do `funkin.assets`).
O jeito mais simples é ligar o clone oficial como dependência:

```sh
mkdir -p dependencies && ln -s ~/funkin-assets-partial dependencies/funkin-assets
```

(ou copiar `preload/images/charSelect/`, `preload/images/freeplay/`,
`preload/data/ui/freeplay/styles/` e `preload/sounds/CS_*.ogg` para `assets/preload/`).

| O quê | Arquivos (`preload/`) |
|-------|----------|
| Character Select | `images/charSelect/{charSelectBG,curtains,charLight,foregroundBlur,chooseDipshit,charSelector}.png`, `{dipshitBacking,dipshitBlur,charSelectorConfirm,charSelectorDenied}.{png,xml}`, `<nome>Nametag.png` (`bf` → `boyfriendNametag`), atlas do Animate `barThing/`, `lock/`, `<id>Chill/` |
| Freeplay | `images/freeplay/freeplayBGweek1-<estilo>.png`, `freeplayCapsule/capsule/freeplayCapsule[_pico].{png,xml}`, `freeplayCapsule/{bpmtext,difficultytext}.png`, `freeplayCapsule/{new,bignumbers,smallnumbers}.{png,xml}`, `{favHeart,highscore,rankbadges,freeplaynightmare}.{png,xml}`, `freeplay{easy,normal,hard,erect}.png`, `freeplaySelector/freeplaySelector.{png,xml}`, `clearBox.png`, `icons/<id>pixel.{png,xml}`, atlas do Animate `freeplayStars/` e o DJ de `data/players/<id>.json` (`freeplay-boyfriend/`, `freeplay-pico/`) |
| Dados | `data/players/*.json`, `data/ui/freeplay/styles/<estilo>.json` (fundo, cápsula, cor do texto, atraso) |
| Sons | `sounds/CS_confirm.ogg`, `CS_locked.ogg`, `CS_unlock.ogg` (sem eles: `confirmMenu`/`cancelMenu`) |
| Fonte | `assets/fonts/vcr.ttf` (fora do `preload/`; sem ela, fonte embutida) |

O que os mods podem trocar aqui, sempre na ordem mod → jogo → reserva:

- **Dificuldades:** easy/normal/hard e qualquer outra que tenha chart (`erect`, `nightmare`, `insane`...), com recorde próprio
  (pontos, precisão e erros), sempre na ordem easy, normal, hard, erect, nightmare, outras.
- **Erect/Nightmare incompletos:** falta a dificuldade → toca a mais parecida do mesmo chart; falta o chart ou o `Inst` da
  variação → toca a música comum inteira; faltam as vozes → só o instrumental. Sempre com aviso no terminal, e o recorde
  conta para a dificuldade que tocou. O áudio segue `instrumental`, `playerVocals` e `opponentVocals` da metadata; num mod
  da Psych, `Inst-erect.ogg` ao lado do comum vale para Erect e Nightmare.
- **Mod da Psych sem metadata:** ordem, título, semana e ícone vêm de `weeks/*.json`; sem semana, título e BPM vêm do chart.
- **Ícone da cápsula:** `freeplay/icons/<id>pixel` (e sem os `-sufixos`: `mom-car` → `mom`) → `icons/icon-<id>` → `bf`.
- **Atlas:** um mod só com o `.png` recolore o atlas do jogo; rótulo que falta no atlas do mod vem do atlas do jogo.

Atlas do Adobe Animate são "assados" em textura ao abrir a tela (até 64 quadros únicos e
2048×2048 por animação). Sparrow com `rotated="true"` é suportado.
