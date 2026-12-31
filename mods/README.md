# mods/

MoonLua Engine v0.1.7-alpha.

Coloque cada mod numa pasta própria: `mods/<nome-do-mod>/`. O que estiver no mod
substitui o arquivo de mesmo caminho em `assets/` (ex.: `mods/MeuMod/images/foo.png`
vence `assets/images/foo.png`).

```
mods/
  pack.json                 (opcional) ordem/ativação, se não houver modsList.txt
  MeuMod/
    pack.json               {"name": "...", "description": "...", "color": [r,g,b], "restart": false, "runsGlobally": false}
    data/  songs/  images/  stages/
    scripts/                scripts globais (.lua roda no sandbox; de .hxc rodam só os de música e cenário, abaixo)
    custom_events/          <Evento>.lua / .hx / .txt
    custom_notetypes/       <Tipo>.lua / .hx
```

Basta a pasta estar aqui: não é preciso importar nem ter o `.zip`. Copiada com o jogo aberto, ela aparece ao entrar no menu
de Mods. Também servem:

- a pasta que ficou dentro de outra ao extrair (`mods/MeuMod/MeuMod v2.0/data/...`, até três níveis);
- o jogo inteiro extraído (`mods/MeuMod/assets/...`), com os pacotes do `mods/` dele. O executável nunca é aberto;
- charts agrupados numa pasta de `data/` (`data/songData/<música>/`), além de `data/<música>/` e `data/songs/<música>/`.

O jogo aceita, com um `WARN` no log, JSON com vírgula sobrando, comentário ou campo repetido, e `&` solto no XML das folhas.
Imagens `.webp` e `.jpg` precisam do `ffmpeg` instalado. Um cenário da Psych feito só em Lua é montado ao carregar a música
(o que ele faz a cada quadro, em `onUpdate`, não). Vídeos no meio da música (`makeVideoSprite`, `startVideo`) usam o `ffmpeg`.

O que não tem suporte sai no log, uma linha por evento ou nota, e a música segue:

```
[compat] WARN evento="Sacar Lava" música="I Hate You" vezes=44 primeiro=35.7s valor1="650" valor2="" ação=ignorado
```

Para dar suporte, ponha um `custom_events/<Evento>.lua` no overlay (abaixo).

## Apagar um mod

Menu de **Mods**, escolha o mod e aperte **Delete** (ou o botão "Apagar"). Depois de confirmar, saem do disco a pasta dele e o
overlay (`mods/.overlay/<mod>/`). Os recordes e uma cópia do overlay ficam guardados e voltam se o mod for instalado outra vez,
mesmo noutra versão. Se a cópia do overlay falhar, nada é apagado.

## Baixar mods pelo jogo

Menu principal → **Mods** → **Tab** (ou o botão "Baixar mods"). Lista os mods do GameBanana: Cima/Baixo (ou mouse)
escolhe, Esq/Dir muda de página, Tab busca pelo nome, Enter baixa, Esc cancela o download ou volta.

- **C** troca a categoria. A primeira, "Jogáveis", junta *Executables* e *Mod Folders*. **O** troca a ordem.
  Na ordem por atualização o GameBanana só devolve os mods que já foram atualizados alguma vez.
- As páginas ficam guardadas por 10 minutos na pasta de configuração (`cache/gamebanana/`). **F5** busca de novo.
  Sem rede, ou com o limite de acessos do site estourado, vale a cópia guardada, com um aviso.
- O download é feito pelo próprio jogo (HTTPS nativo). Não precisa de conta nem chave.
- O pacote é extraído em `mods/.staging/` e só depois vai para `mods/<nome>/`. Caminhos com `..`, absolutos ou links
  recusam o pacote inteiro. Pastas que não vieram do downloader nunca são substituídas.
- `.zip` abre sempre. `.7z` e `.rar` precisam de um programa do sistema: `bsdtar`, `7z`/`7za`/`7zz` ou `unrar`
  (no Windows, o `tar` que vem com ele).

O mod entra ativo e a pasta ganha um `.moonlua-meta.json` (id e versão), usado para mostrar INSTALADO ou ATUALIZAR.
Atualizar troca a pasta inteira: o que você mudou à mão deve ir para o overlay (abaixo).

### Mods que são um executável

O jogo do mod nunca é executado. Do pacote saem só os assets (`.json .xml .txt .png .ogg .wav .mp3 .mp4 .webm .lua .hx
.hxc .hxs .frag .vert .ttf .otf`); `.exe`, `.dll`, `.ndll`, `.so` e parecidos são descartados, também quando vêm com outra
extensão. Um `meta.json` diz de onde ele veio. O que o mod fazia no código do executável não vem junto.

Vêm as pastas `assets/`, `mods/` e `content/` (a do NightmareVision), com os pacotes ligados no `modsList.txt`. Até a v0.1.7-alpha de 2026-12-30
a `content/` ficava de fora: um mod instalado antes disso aparece sem músicas, com um `[mods] WARN` no log, e precisa ser reinstalado.

### NightmareVision

As músicas são lidas nos três layouts que ele já teve, em `mods/<mod>/` ou em `content/<mod>/`:

```text
data/<música>/<música>-hard.json    songs/<música>/Inst.ogg          weeks/<semana>.json
songs/<música>/<música>-hard.json   songs/<música>/Inst.ogg          weeks/<semana>.json
songs/<música>/charts/hard.json     songs/<música>/audio/Inst.ogg    data/weeks/<semana>.json
```

**Cenário.** `stages/<cenário>.json` só diz os lugares, o zoom e a câmera; as camadas são postas pelo script de mesmo nome, `stages/<cenário>.hxs` (ou um
`.hx` com `onLoad()`). A engine lê esse script e percorre a música com ele uma vez, na carga; nada dele roda fora dessa caixa. Junto vão os
`.hx`/`.hxs` de `scripts/`, os da música (`data/<música>/`, `songs/<música>/`) e os de `custom_events/<Evento>`. Os caminhos partem da pasta do mod, sem
diferenciar maiúsculas:

| O script pede | Arquivo |
|------|----------|
| `Paths.image("stages/x/fundo")` | `images/stages/x/fundo.png` |
| `Paths.getSparrowAtlas("stages/x/gente")` | `images/stages/x/gente.png` + `.xml` |
| `new Character(x, y, "id")`, `personagem.load("id")` | `characters/id.json`, e em `images/` a folha que ele diz (às vezes em `images/stages/`) |
| `Paths.video("transitions/x")` | `videos/transitions/x.mp4` |
| `Paths.sound("notes/x")` | `sounds/notes/x.ogg` |
| `arrowSkin` do chart | `noteskins/<nome>.hx`: a folha que o `bfSkin()` devolve |
| tipo de nota | `custom_notetypes/<tipo>.hxs`: `note.texture` e `note.ignoreNote` |

- `add()` põe atrás dos personagens, `foreground.add()` na frente, e um sprite com `cameras = [game.camOther]` cobre até o HUD.
- Valem `onLoad`, `onCreate`, `onCreatePost`, `onCountdownTick`, `onSongStart`, `onBeatHit`, `onStepHit`, `onSectionHit`, `onUpdate`, `onEvent`, `goodNoteHit`, `noteMiss` e
  `opponentNoteHit`; tweens, `FlxTimer`, `finishCallback`, vídeos no meio da música, `isCameraOnForcedPos`, `opponentSingArray`, `modManager.setValue` e legendas.
- **O que depende de quem joga** roda com a partida, numa thread à parte: `goodNoteHit(nota)` e `noteMiss(nota)` são chamados com os acertos e os erros de
  verdade, e com eles o `onUpdate` e as batidas que usam o que os dois mudaram. Valem `game.health` (tirar, dar e pôr um valor), `healthGain` e `healthLoss`
  (vezes o que cada nota dá e tira), `FlxG.keys.justPressed.X`, `controls.NOTE_LEFT_P`, `load()` e poses, sons, sprites, medidores com `clipRect` e
  `BlurFilter`. `Mecânicas: DESLIGADAS` nos modificadores tira tudo isto, e as notas contam como acertadas para o cenário.
- O script vê `ClientPrefs.easyMechanics` ligado: as mecânicas são as da versão fácil do mod.
- Um shader próprio só vale se a engine tiver um equivalente (`pixel`, `blur`, `glitch`... pelo nome).
- As cutscenes que o script só toca no modo história (`presongCutscene`, `onEndSong`) e o que o mod tinha dentro do `.exe` (HUD, menus, Game Over) não vêm.

O que faltar sai no log uma vez, com todos os caminhos tentados: `[nmv] WARN música=... cenário=... falta=imagem pedido="images/..." procurado="..."`. `[nmv] música=...
diferente=...` diz o que ficou diferente do mod, e `trechos que não se leem` conta o que o leitor de scripts pulou.

**Ícones.** `images/icons/icon-<id>.png`, com o `id` do `healthicon` do personagem. Sem ele, `icon-face`, com um `[icon] WARN` e os caminhos. Quando o mod guarda os ícones
noutro lugar (uma folha do HUD) ou não tem nenhum, `data/icons.json`, do mod ou do overlay dele, diz de onde tirar cada um:

```json
{"heroi": {"image": "ui/HPbar", "idle": "Neutro", "losing": "Perdendo"},
 "vilao": {"image": "characters/Vilao", "idle": "parado", "clip": [40, 20, 470, 470]}}
```

A chave é o `healthicon` ou o nome do personagem (o nome vence, para personagens que dividem o mesmo ícone). `idle` e `losing` são prefixos do XML; sem os dois, a imagem
inteira. `clip` é `[x, y, largura, altura]` dentro do quadro. Vale para mods de qualquer engine.

### Áudio que não aparece

Uma música sem `Inst` toca muda: nenhuma outra entra no lugar. O log diz `[audio] WARN música=... falta="Inst" procurado=...`, com as pastas
procuradas e os outros sons que há nelas. Ao abrir uma música, `[audio] música=... inst=... vozes=...` diz que arquivos estão tocando.
O `Inst` e as vozes também podem ser `.wav`, `.mp3`, `.flac` ou `.m4a`, que precisam do `ffmpeg` instalado; o `.ogg` da mesma pasta vence.
Maiúsculas não contam, e `songs/dadbattle/` acha `data/dad-battle/` se não houver outra pasta parecida.

### Mods com link externo (Google Drive, MediaFire...)

O jogo mostra os links. Um arquivo do MediaFire é baixado e instalado com Enter; se o site pedir verificação, recusar ou mudar
a página, o link abre no navegador, como os dos outros sites. Depois de baixar por lá, aperte **I** (importar arquivo local): aparecem os
pacotes de `import/` (na pasta do jogo), os soltos em `mods/` e os da pasta de downloads. Tab deixa digitar outro caminho.

## Overlay: mudanças que sobrevivem à reinstalação

`mods/.overlay/<pasta do mod>/<mesmo caminho>` vence o arquivo do mod e nunca é apagado ao atualizar (só ao apagar o mod). É onde ficam os
arquivos da engine para um mod: `data/songs/<música>/encounters.json`, `data/notekinds.json`, `data/eventhooks.json`,
`data/songcast.json`, `data/modifiers.json`, `data/videos.json`, `data/gimmicks.json`, `data/hud.json`, `data/screens.json`, `data/icons.json` e `data/skins.json`. Também aceita Lua: `stages/<cenário>.lua`, `custom_events/<Evento>.lua`.

As cópias ficam em `overlays/<id>/<número>/`, ao lado de `mods/` (as três últimas). Um mod que está sem overlay recebe o dele ao
abrir o jogo. Os pacotes da engine já trazem a do Codename Lullaby v1.0. Para voltar ao mod puro de vez, apague também `overlays/<id>/`.

`data/notekinds.json` diz o que cada tipo de nota faz (todos os campos são opcionais). Sem ele, a engine deduz pelo nome
(`poison`, `bomb`... = não tocar) e pela folha `*NOTE_assets`, com um `WARN`:

```json
{"kinds": {"Nota veneno": {"avoid": true, "touchMisses": true, "hit": {"health": 0.24}, "art": "poisonMario_NOTE_assets"},
           "Moeda": {"optional": true}, "Bala": {"miss": {"health": 0.6}, "singer": "nobody"}}}
```

A vida vai de 0 a 2. `singer`: `owner`, `girlfriend`, `both` ou `nobody`.

`data/videos.json` diz as cutscenes de músicas cujos scripts a engine não lê, e a imagem que fica no lugar de um vídeo que não toca:

```json
{"songs": {"minha-musica": {"intro": "abertura", "outro": "fim"}}, "stills": {"abertura": "cutscenes/abertura"}}
```

Para conferir se eles ainda combinam com o mod (arte, sons e os scripts de onde os números saíram):

```
cargo run --example check_mod_data -- mods/<pasta do mod>
```

O mod não precisa estar ligado. Com `--update`, aceita a versão atual dos scripts, depois de você conferir os números.

## Ordem e ativação

No jogo: menu principal → **Mods** (logo acima de Options). Enter ativa/desativa, Esq/Dir muda a prioridade
(o de cima vence). Vale na hora e fica em `mods.json`, na pasta de configuração da engine
(`~/.config/moonlua-engine/`; `%APPDATA%\moonlua-engine\` no Windows). O selo ao lado do nome (V-Slice, Codename,
Psych, NightmareVision, Desconhecida) sai do conteúdo da pasta, ou do que o mod declara (abaixo).

### Engine e compatibilidade declaradas

Três campos opcionais no manifesto do mod (`pack.json`, `_polymod_meta.json` ou `meta.json`), ou num `pack.json` em `mods/.overlay/<mod>/`, sem mexer no mod:

```json
{"name": "Meu mod", "engine": "Psych", "compat": ["NightmareVision"], "tags": ["NightmareVision", "horror"]}
```

- `engine` troca o selo da engine. `compat` e `tags` põem mais um selo ao lado, para cada engine reconhecida: NightmareVision (ou `NMV`), Psych, P-Slice, V-Slice e
  Codename. Maiúsculas, espaços, traços e a versão não contam; outra palavra é ignorada. Aceitam texto, lista ou objeto.
- Um mod com o selo NightmareVision (declarado, ou por estar em `content/`) usa o perfil de efeitos de nota no jeito dela: sem halo nem brilho nos sustains, com o respingo
  na cor da coluna. É a camada mais fraca: o `notefx.json` do jogador e o do mod vencem, e só vale nas músicas desse mod. Os números estão em `src/note_fx/profiles.json`.

### Que arquivo vale

Fora de uma música, e nas músicas do jogo, o mod de cima na lista vence. **Durante a música de um mod**, os arquivos dele vêm primeiro e os outros mods ficam atrás, na ordem da
lista: um personagem, evento, cenário ou seta de mesmo nome de outro mod não entra no lugar do dele. O que ele não tem vem dos outros e, por fim, do jogo. Os remendos
`_merge/` de outros mods não mexem num arquivo que é dele. Scripts globais (`scripts/`) de todos os mods ativos continuam a rodar. Ao sair da música, volta a ordem da lista
e as imagens dela saem da placa.

Um mod feito para mudar outro diz isso no manifesto, e com ele acima na lista continua a vencer: `"patches": ["pasta ou nome do outro"]`, ou o `dependencies` do Polymod.

### Skins

Menu principal → **Skins**: uma tela só dela, fora de Options. Cima/Baixo escolhe o lugar (Boyfriend, Girlfriend, oponente, setas), Esq/Dir passa as skins com a prévia
no palco, **Enter veste**, Tab mostra as poses, Delete volta à Default, Esc grava e sai. A última linha é o **Forçar**. Vale na próxima música que abrir. Sem rede.

#### Mods de skin do Psych Online

Funcionam como vêm, sem converter nada: a pasta do mod em `mods/` (com o mod ativo) ou em `skins/`, ao lado de `mods/`. Um `.zip` precisa ser extraído; uma pasta por fora
do conteúdo não atrapalha. Um personagem é uma skin quando vem em duas versões, uma para cada lado, pelo fim do nome do `.json` em `characters/`:

| oponente | jogador | |
|---|---|---|
| `nome` | `nome-player` | Psych Online até o 0.13 |
| `nome-opponent` | `nome` | Psych Online do 0.14 em diante |
| `nome` | `nome-playable` | V-Slice e GameBanana |
| `nome-left` | `nome-right` | UMM |

- Cada uma aparece em Boyfriend e em oponente, com a versão daquele lado, e toma o lugar de quem estiver lá. Também aparece em Girlfriend se tiver `danceLeft` e `danceRight`.
- `nome-pixel-player`, `nome-christmas-player`, `nome-car-player`, `nome-blazin-player` (e o mesmo do lado do oponente) entram quando o personagem da música tem esse fim
  de nome. Sem a versão, vai a comum.
- Setas: as de `images/noteSkins/list.txt` e todo `images/noteSkins/NOTE_assets-<nome>.png` com `.xml`; sem folha, a grade de `images/pixelUI/noteSkins/`.
- Uma imagem que o personagem cita e o mod não traz é procurada no jogo, como lá.
- Só em `skins/<pasta>/`, sem `skin.json`: um personagem sem par vale para os dois lados, e uma folha `images/NOTE_assets` solta vale como setas.
- Não são lidos: os mixes por personagem (`characters_weeks/`) e a troca da caixa de som pela skin do jogador.

#### Declaradas em JSON

`data/skins.json` de um mod ativo (ou do overlay dele) e `skins/<pasta>/skin.json`, com os arquivos da skin na mesma pasta. Numa pasta com os dois, o que o JSON declara
vem primeiro e não se repete:

```json
{"skins": [
  {"id": "neon", "name": "BF Neon", "slot": "bf", "character": "bf-neon", "variants": {"bf-car": "bf-neon-car"}},
  {"id": "vilao", "slot": "opponent", "character": "dad-neon", "replaces": ["dad", "monster"]},
  {"id": "setas", "name": "Setas neon", "slot": "notes", "strums": "noteSkins/NEON_assets"}]}
```

- `slot`: `bf`, `gf`, `opponent` ou `notes`. `character` é um personagem comum (`characters/<id>.json` da Psych ou `data/characters/<id>.json` do V-Slice, com as imagens dele).
- `replaces`: de quem ela toma o lugar; sem isto, `bf`, `gf` ou `dad`; `"*"` = de qualquer um. `variants`: quem entra no lugar de cada versão (`bf-car`...). Uma versão que
  não está em nenhum dos dois, como o `bf-pixel`, fica como é.
- Setas: `strums` como no `hud.json` (folha com XML ou grade), ou `noteStyle` com o id de um `data/notestyles/`.

#### Quem vence, e o que sai no log

- O que a música pede e o que um mod troca (o JSON ou a imagem do personagem, as setas) vencem a skin, com uma linha `[skins]` no log. **Forçar** ligado, a skin vence.
- Os arquivos de uma skin são procurados primeiro na pasta dela. Se a escolhida sumir, vale a Default e a escolha fica guardada.
- Voz, Game Over declarado pela música e recordes não mudam. A GF que canta no lugar do oponente (Tutorial) não usa a skin de oponente.
- Só a skin em exibição ocupa a placa no menu, e nada dela sobra ao sair do menu ou da música.

```
[skins] WARN pasta="mods/X" skin="raposa" motivo="falta images/characters/raposa.png" ação=ignorada
[skins] WARN pasta="skins/Y" skin="" motivo="sem skin.json, sem personagem em characters/ e sem setas em images/noteSkins/" ação=ignorada
[skins] WARN arquivo="skins/z.zip" motivo="pacote fechado" ação="extraia numa pasta de skins/"
[skins] WARN skin="mods/X:raposa" motivo="não existe mais ou o mod dela está desligado" ação="vale a Default"
```

A miniatura é o primeiro PNG válido entre `_polymod_icon`, `pack`, `pack-pixel`, `icon`, `modicon`, `mod_icon`,
`cover`, `thumbnail`, `thumb`, `preview`, `logo` e `banner`, na raiz do mod e depois em `images/`; por último, o
primeiro `images/icons/icon-*.png`. Sem nenhum, aparece a inicial do mod.

O `mods.json` vale mais que os arquivos abaixo para os mods que ele cita; apague-o para voltar a eles:

- `modsList.txt` na raiz do jogo (ou em `mods/`), formato da Psych Engine:
  `MeuMod|1` ativa, `MeuMod|0` desativa. O **primeiro** da lista tem prioridade.
- Sem `modsList.txt`, vale `mods/pack.json`:
  `{"mods": ["MeuMod", {"name": "Outro", "enabled": false}], "disabled": ["Velho"]}`.
- Mods que nenhuma lista cita entram ativos, depois dos listados.

Pasta vazia ou ausente: o jogo usa só `assets/`. JSON quebrado gera um aviso no
log e é ignorado; nunca derruba o jogo.

Não coloque assets oficiais do FNF aqui para redistribuir.

### Adesivos da transição

Entre um menu e uma música, na ida e na volta, adesivos cobrem a tela e a descobrem do outro lado, como no V-Slice. Entre dois menus continua o degradê. O formato é o dele,
em mods, em `assets/`, em `dependencies/` ou em `skins/<pasta>/`:

- `data/stickerpacks/<id>.json` (0.7 em diante). Os caminhos são de `images/`:

  ```json
  {"version": "1.0.0", "name": "Meu pacote", "artist": "eu", "stickers": ["transitionSwag/meu-set/raposa1", "transitionSwag/meu-set/raposa2"]}
  ```

- `images/transitionSwag/<set>/stickers.json` (até o 0.6), com as figuras ao lado dele. Cada entrada de `stickerPacks` é um pacote, de id `<set>/<entrada>`:

  ```json
  {"name": "Meu set", "artist": "eu", "stickers": {"raposa": ["raposa1", "raposa2"], "gato": ["gato1"]}, "stickerPacks": {"all": ["raposa", "gato"]}}
  ```

- Uma figura com um `.xml` do Sparrow ao lado vira um adesivo por quadro. O lado maior fica entre 180 e 520 px na tela.
- Sons: um `.ogg` de uma pasta sorteada de `sounds/stickersounds/<pasta>/` por adesivo. Sem eles, a transição é muda.

**Qual pacote:** Options → Aparência → **Adesivos**. AUTO usa o `playData.stickerPack` da metadata da música, depois o `stickerPack` do `data/players/<id>.json` dono do
personagem, depois o pacote `default`, depois o primeiro que existir. OFF volta ao degradê. Escolhido um pacote, é sempre ele. Dois com o mesmo id: vale o do mod de cima.

As imagens só ficam na placa durante a transição (até 48 por vez; num pacote maior, sorteadas). Se um pacote não abre, tenta-se o seguinte; se nenhum abre, vale o degradê e
a troca de tela não espera. As partidas do Online não têm adesivos: a contagem é a mesma nos dois jogadores.

```
[stickers] WARN arquivo="mods/X/data/stickerpacks/a.json" motivo="o pacote `a` não tem nenhuma imagem no disco" ação=ignorado
[stickers] WARN pacote="a" motivo="não existe mais ou o mod dele está desligado" ação="escolha automática"
[stickers] WARN motivo="nenhuma imagem de adesivo abriu" ação="vale a transição comum"
```

### Dificuldades de uma música

A lista tem as de sempre que existirem, nesta ordem: Easy, Normal, Hard, Erect e Night (`nightmare`). Outra só aparece se o mod a **declara**: na lista de
dificuldades da semana (`difficulties`), na metadata ou no próprio chart, ou como papel em `roles`. Se o mod não diz quais são as dele, vale o nome do arquivo
(`musica-insane.json`), menos as sobras de quem o fez (`copy`, `backup`, `old`, `test`, `(2)`...). Maiúsculas e repetições contam como uma só. Uma música
que ficaria sem nenhuma mantém o que tem. O arquivo que não entra na lista continua no disco.

### Personagens de uma semana

O Story Mode deixa escolher quem joga uma semana (Q e E) quando o mod descreve dois ou mais personagens, um arquivo cada, em
`data/ui/storymenu/<pasta>/<id>.json`:

```json
{"songs": ["musica-a", "musica-b"], "levelName": "OUTRA NOITE", "color": "#413CAE",
 "weekGraphic": {"assetPath": "storymenu/titles/semana-ana"},
 "nametag": {"assetPath": "charSelect/anaNametag", "scale": [0.5, 0.5], "offsets": [0, -10]},
 "props": [{"assetPath": "storymenu/props/ana", "scale": 1, "offsets": [150, 80], "animations": [{"name": "idle", "prefix": "idle0", "frameRate": 24}]}]}
```

- Só `songs` e `props` são obrigatórios. `props` tem o formato das semanas (`data/levels`): oponente, jogador e GF, com posição, escala e animação.
- A escolha aparece na semana do mesmo mod que tem essas músicas. O nome da pasta é livre.
- O `<id>` é a variação das músicas (`musica-a-metadata-<id>.json`). Sem ela, o personagem joga a música comum; ele vem primeiro.
- As setas são a folha que o script do mod abre para essa tela. Sem ela, aparecem `<` e `>`.
- Semana sem isso, ou com um personagem só, continua sem a escolha, mesmo que as músicas tenham mixes: eles ficam no Freeplay.

### Cenas e falas no script da música

No Story Mode, a engine executa do script de uma música (`scripts/songs/*.hxc`) só o que monta uma cena com `new Sequence(...)`: `new`, `onCreate`,
`onCountdownStart`, `onUpdate` (durante a cena) e `onSongEnd`, mais as classes de `scripts/` que eles criam, como um sistema de falas do próprio mod. As falas
são o JSON que essa classe lê (`data/dialogue/...`), em qualquer formato.

- Tem equivalente: sprites (folha e Adobe Animate), textos digitados e com fonte do mod, sons, câmera (`tweenCameraToPosition`, `tweenCameraZoom`, `fade`, `flash`,
  `shake`), poses do elenco, props do cenário, `FlxTween`, `FlxTimer`, `Sequence`, `Json.parse(Assets.getText(...))` e `VideoCutscene`.
- Também: `FlxBar`, `FlxBitmapText` (fonte `.fnt` em texto ou XML, ou uma grade de letras), `FlxSave` (só com os valores que o script dá com `??=`;
  nada é gravado) e os shaders da lista abaixo.
- O que não tem sai uma vez no log (`[cena] ... não tem equivalente`) e a cena segue sem ele.
- Enter é o `CUTSCENE_ADVANCE`. Esc é o `BACK`: se o script não faz nada com ele, a cena toda é pulada.
- Cena que falha, gasta contas demais ou para sem começar a música acaba sozinha, com um `[cena] WARN`.
- `startConversation` e o vídeo antes da música continuam por conta da engine. Vídeos servem de `videos/` ou `videos/videos/`.

### O script durante a música

O `.hxc` da música (`scripts/songs/`) e o do cenário (`scripts/stages/`) de um **mod** também rodam com a música andando, no Story e no Freeplay, com os mesmos
sprites e limites das cenas. O log diz `[script] música=... roda com a música`.

- Ganchos: `buildStage` (cenário), `onCreate`, `onCountdownStart`, `onSongEvent`, `onStepHit`, `onBeatHit`, `onUpdate`, `onGameOver` e `onSongRetry`. O script
  precisa ter `onStepHit`, `onBeatHit`, `onSongEvent` ou `onUpdate`.
- HUD: sprites em `camHUD` e `camCutscene` (com `zIndex` abaixo de 800, por baixo das notas), `camHUD.alpha`, barras e textos. É assim que funcionam uma bomba que
  conta o tempo, uma tela que escurece ou um medidor.
- Setas: `playerStrumline` e `opponentStrumline` com `x`, `y`, `alpha`, `visible` e `strumlineScale`; `getByIndex(i)` ou `strumlineNotes` com `x`, `y`, `alpha`,
  `angle` e `visible` de cada uma. Dá para esconder todas e mostrar uma por beat.
- Partida: `health` se lê e se muda; `Conductor`, `event.step`, `event.beat` e `event.eventData`; poses, opacidade, cor, posição e `idleSuffix` do elenco;
  props do cenário por `getNamedProp`.
- Não rodam: `onNoteHit`, `onNoteMiss` e afins, scripts de personagem, de tipo de nota e de evento. Para notas, veja *Efeitos de nota*.
- Um script que quebra, ou passa de 6 ms por 90 quadros seguidos, para com `[script] WARN` e a música segue sem ele.

**Shaders.** O GLSL do mod não é compilado. Viram os efeitos da engine, nos dois backends: `AdjustColorShader` (matiz, saturação, brilho e contraste, em sprite, personagem ou
câmera), a parte de cor do `DropShadowShader` (sem o contorno de luz) e o `.frag` que a engine reconhece pelo nome do arquivo (separação de cores, linhas de vídeo, vinheta).
Outro `.frag` não desenha nada e deixa um aviso.

### Tradução dos diálogos

Options > Idioma > Diálogos escolhe em que língua os mods falam: **English** (o padrão: a fala do mod, sem tocar nela) ou **Português (BR)**. É separado do idioma
das telas. Vale para `data/dialogue/`, os `dialogue.json` da Psych e as falas que um script abre ou escreve. A tradução vem do primeiro lugar que a tiver:

1. **Do mod.** O arquivo inteiro traduzido, para `data/dialogue/x/oi.json`: `data/dialogue/x/pt-BR/oi.json`, `data/dialogue/pt-BR/x/oi.json`,
   `locales/pt-BR/data/dialogue/x/oi.json` ou `data/dialogue/x/oi.pt-BR.json` (também `oi-pt.json` e `oi_pt.json`; a pasta pode ser `pt_BR` ou `pt`). No lugar do arquivo
   inteiro, serve uma tabela `{"fala original": "tradução"}`. Ou um pacote em `mods/<mod>/translations/pt-BR/`.
2. **De um pacote**, sem mexer no mod: `translations/pt-BR/*.json`, na pasta de configuração do jogador (vence) ou na do jogo.
3. **Sem tradução**, a fala original. Uma fala que falta não some nem trava a cena, e um arquivo estragado só deixa `[tradução] WARN`.

O pacote:

```json
{
  "name": "Meu Mod em português",
  "mods": ["pasta-do-mod"],
  "lines": {"Hello there.": "Olá.", "Let's go!": "Vamos!"},
  "files": {
    "data/dialogue/x/oi.json": {
      "lines": {"Fine.": "Tá bom."},
      "patch": {"dialogue": {"3": {"textData": {"size": 38}}}}
    }
  }
}
```

- `mods`: pastas ou nomes a que ele se aplica; vazio = todos. `lines` vale em qualquer arquivo; `files` só naquele, e vence `lines`.
- Só campos de fala são trocados (`text`, `dialogue`, `dialog`, `line`, `lines`, `message`). Nomes de animação, de som e de personagem nunca.
- `patch` muda outros campos, como o tamanho da letra quando a frase traduzida não cabe no balão. Numa lista, a chave é a posição, a partir de 0.
- Letra acentuada que a fonte do mod não desenha sai sem o acento.

`translations/pt-BR/x-pansion-demo.json` é um exemplo completo. Para começar um, na pasta do jogo:

```
cargo run --release --example dialogue_pack -- mods/<mod> translations/pt-BR/<mod>.json
```

O arquivo sai com todas as falas e a tradução vazia (vazia = original). Rodar de novo mantém o que já foi traduzido e junta o que falta. Falas escritas direto no script não entram:
copie-as para `lines` à mão.

**Tradutor automático.** A engine não traz nenhum. Um tradutor, local ou online, é um programa à parte que preenche os `""` de um pacote e o grava em `translations/pt-BR/` (de
preferência com outro nome e trocando o arquivo no fim, com `rename`). A engine lê os pacotes ao abrir cada conversa, nunca num quadro, então ela não espera por ele: a fala ainda
não traduzida aparece no original e a próxima conversa já usa o que foi gravado. Se um dia ele for parte da engine, o lugar é uma thread que só grava esse arquivo.

### Lugar da semana na lista

Uma semana de nome próprio fica no fim do Story e do Freeplay. O mod pode pedir outro lugar, no JSON dela (`data/levels/<id>.json`):

```json
{"name": "MINHA SEMANA", "songs": ["musica-a"], "after": "week6"}
```

Também vale o que os scripts de menu dos mods já fazem, `insertAfterWeek('week6', ['minhasemana'])`, com a lista escrita ali ou numa `var` do mesmo arquivo; o script é lido,
não executado. O JSON vence o script. Se a outra semana não existe, nada muda.

O evento `SetTargetBopSpeed` (`{"target": "dad", "rate": 0.5}`) diz de quantos em quantos beats um personagem ou prop do cenário dança: 0.25 é um step e 0 o deixa
parado.

### Efeitos de nota

Halo da cor da direção atrás das setas, brilho nos sustains, faíscas nos acertos e luz atrás da receptora que segura. O jogador dosa em Options → Aparência →
**Efeitos de nota** (OFF, SUAVE ou COMPLETO). Um mod muda o perfil em `data/notefx.json` (dele ou do overlay), e o jogador pode pôr um `notefx.json` seu na pasta de
configuração, que vale por baixo do mod. Todo campo é opcional:

```json
{"halo": 0.6, "holds": 0.6, "hits": 1, "size": 1.7, "colors": ["#C24B99", "#00FFFF", "#12FA05", "#F9393F"],
 "splash": {"image": "respingos", "start": "respingo %", "fps": 24, "scale": 1, "offset": [0, 0]},
 "cover": {"image": "chama%", "start": "abre%", "loop": "gira%", "end": "fecha%", "pixel": false},
 "kinds": {"Tipo de nota": {"halo": 0.8, "color": "#FFD000"}},
 "songs": {"musica": {"halo": 0}}}
```

- `halo`, `holds` e `hits` vão de 0 (desligado) a 1; `size` é o tamanho do halo, em setas; `colors` segue a ordem esquerda, baixo, cima, direita.
- `splash` e `cover` põem a arte do mod (Sparrow) no lugar das faíscas e em cima de quem segura. `%` vira `Purple`, `Blue`, `Green` ou `Red`. `"image": ""` tira a da camada de baixo.
- Uma nota com shader, com arte própria ou que é armadilha fica **sem** halo, a não ser que `kinds` diga outra coisa.
- Sem o arquivo, uma música cujos scripts mexem nos próprios respingos (`splash`, `holdCover`) fica sem os da engine nos acertos; o halo continua.
- Com as luzes piscantes desligadas nada pulsa nem estoura. Se a placa recusar a textura, os halos viram círculos. Um campo errado sai como `[notefx] WARN`.

### Munição de um tipo de nota

`"ammo"` em `data/notekinds.json` dá um limite de notas perdidas a um tipo: cada uma gasta uma bala, e a que passa depois da última é
derrota. O chart pode declarar o dele, que vale mais: `"ammo": {"Bala": 5}` (ou `"ammo": 5`, para todo tipo que tem munição) ao lado de
`"bpm"`. Sem limite nenhum, vale o `miss` do tipo. O log mostra `[notes] munição ... estado=atingido` e `estado=ultrapassado`.

```json
{"kinds": {"Bala": {"miss": {"health": 0.6}, "ammo": {"limit": 3, "image": "hud/balas", "anim": "Bala "}}}}
```

`image` e `anim` (opcionais): o sprite do cenário que mostra as balas e o começo do nome das animações dele (`Bala 2`, `Bala 1`...).

### Eventos que o mod faz no próprio código

`data/eventhooks.json` ensina à engine um evento do chart:

```json
{"events": {
  "Golpe": {"attack": {"cues": [{"sound": "aviso"}, {"at": {"beats": 1}, "sound": "aviso", "opponentAnim": "prepara"}],
                       "hit": {"beats": 3, "ms": 48}, "holdMs": 400, "dodgeAnim": "dodge", "harm": {"health": 1.2, "anim": "hurt"}}},
  "Lava": {"slide": {"image": "lava", "clip": {"prefix": "Lava", "fps": 12}, "at": [-18, 750], "scale": 1.3, "rest": 730,
                     "motions": {"0": {"seconds": 0.25}, "1": {"seconds": 2, "pingPong": true}, "3": {"stop": true}}}},
  "Ataque": {"byStage": {"castelo": "Golpe"}}
}}
```

- `attack`: avisos e um golpe; a tecla de esquiva protege se for apertada até `holdMs` antes dele. Com as mecânicas desligadas em
  Options, não acontece.
- `slide`: leva uma imagem presa à tela até a altura do primeiro valor do evento; o segundo valor escolhe o movimento.
  Com `"leap": {"at": {"ms": 240}, "rise": 800, "upMs": 240, "downMs": 240}`, o oponente salta: é só desenho, a janela da esquiva não muda.
- Em `slide`, `"layer"`: `"underNotes"` (padrão, por baixo das notas) ou `"overNotes"` (por cima das notas e por baixo da barra de vida).
  `"downscroll": {"mirror": 350, "at": -440, "flipY": true}`: com as setas embaixo, a altura `y` vira `350 - y` e a imagem vira de cabeça
  para baixo; `at` é a altura no começo da música. Sem isto, ela fica igual nos dois sentidos.
- `byStage`: usa a regra de outro evento naquele cenário.

Imagem, animação ou som que falta, e `shader` (a engine não os roda): uma linha `[hooks] WARN`, e a música segue sem a peça.

Nos `stages/*.lua`, `setProperty('dadGroup.x', ...)` e `doTweenY('t', 'boyfriendGroup', ...)` movem os personagens (`boyfriendGroup`,
`dadGroup`, `gfGroup`), nas coordenadas do JSON do cenário.
`setScrollFactor('dadGroup', 0.5, 0.5)` muda a distância deles da câmera, e `setProperty('imagem.repeatX', true)` repete uma imagem sem fim
(junto com `velocity.x`, um corredor que passa; `gapX` deixa um espaço entre as cópias).
`doTweenColor('t', 'dad', '000000', 1, 'quadOut')` tinge um personagem ou uma imagem, `doTweenX('t', 'camFollowPos', 200, 1, 'linear')` leva a
câmera a um ponto e `setProperty('isCameraOnForcedPos', false)` a solta. `getRandomInt`, `getRandomFloat` e `getRandomBool` dão sempre a mesma
sequência na mesma música.

Um corpo em pedaços: `setProperty('pernas.owner', 'dad')` prende a imagem ao personagem (posição, cor e opacidade). `ownerIdle` = só aparece
enquanto ele não canta; `ownerLeads` = a pose parada segue os quadros dela; `ownerSing` = `'dx,dy,graus; ...'`, quanto ele balança cantando.

`triggerEvent('Change Character', 'dad', 'id')`: a engine vê o pedido na carga e já deixa o personagem pronto. Sem o JSON ou a folha dele,
quem está em cena continua, com `[scene] WARN evento="Change Character" ... origem=... t=... pedido=... motivo=... ação=...`.

### GF de cada música

`data/songcast.json` diz quem é a GF quando o chart traz um `gfVersion` velho ao lado do `player3` que o mod usa. Vazio = sem GF:

```json
{"girlfriend": {"minha-musica": "gf-assustada", "outra": ""}}
```

Sem o JSON ou a folha dela, fica a do chart, com um `[cast] WARN`.

No mesmo arquivo, `gameOver` diz quem morre e com que som quando é o código do mod que troca isso (todos os campos são opcionais):

```json
{"gameOver": {"minha-musica": {"character": "bf-caindo", "sound": "queda", "music": "gameOverMeu", "end": "gameOverEndMeu"}}}
```

### HUD do mod

`data/hud.json` troca a barra de vida, a linha de pontos, o relógio, as setas e a borda da tela:

```json
{"themes": {"meu": {"bar": "minhaBarra", "color": "F42626", "timer": {"image": "timeBar"}, "strums": "MINHAS_NOTE_assets",
                    "border": {"inset": [8, 5], "radius": 42}}},
 "default": "meu", "byStage": {"cenario-antigo": ""},
 "clock": {"event": "Timebar Gimmick", "songs": {"minha-musica": {"hide": 20.1, "shake": true}}}}
```

- `byStage`: outro tema naquele cenário; vazio = o HUD da engine. Downscroll e upscroll continuam sendo a opção do jogador.
- `timer`: `label` põe uma palavra em cima e `seconds` tira os minutos. Sem `image`, só os números.
- `clock`: o relógio esconde os últimos `hide` segundos, até o evento os devolver ao longo do tempo dele.
- `font`: arquivo em `fonts/` do mod. Sem a pasta ou o arquivo, vale a fonte da engine, com um `[hud] WARN`.
- `shade`: fundo escuro atrás dos pontos, 0 a 1 (sem isto, 0.65). `zoom`: tamanho do HUD inteiro, setas incluídas.
- `texts`: textos soltos, `{"text": "S:{score:6}", "at": [1180, 695], "down": [1180, 40], "size": 70, "align": "right", "color": "FFFFFF"}`. Valem `{score}`,
  `{misses}`, `{combo}`, `{rank}`, `{rating}`, `{ratingCombo}`, `{health}`, `{rings}` e `{time}`; `:6` completa com zeros. Um tema pode ter só textos, sem `bar`.
- `strums` também aceita a grade em pixel art da Psych, sem XML: `{"grid": "pixelUI/NES_NOTE_assets", "scale": 6, "tail": [0, 30]}` (`tail`: a faixa pintada
  de cada casa do `...ENDS.png`, quando sobra margem de um lado só; `tails`: a imagem dos rabos, se tiver outro nome).
- As setas saem do `arrowSkin` do chart; depois do `noteStyle`; depois do tema; depois as comuns.

Sem a imagem da barra, a música usa o HUD da engine, com um `[hud] WARN`.

### O que os scripts do cenário podem fazer

`stages/<cenário>.lua` e `custom_events/<Evento>.lua` rodam uma vez na carga, com os eventos do chart, e viram mudanças com hora marcada. Além do comum da Psych:

- `onSectionHit` (com `mustHitSection` e `curSection`) e `opponentNoteHit` são chamados; `setOnLuas` leva um valor aos outros scripts.
- `loadGraphic(tag, imagem, largura, altura)` e `addAnimation` cortam uma grade sem XML; `doTweenX/Y` em `'tag.scale'` anima o tamanho.
- `setSpriteShader('camGame', nome)` e `setShaderFloat('camGame', variável, valor, [segundos], [curva])`: um shader do mod vira um dos três efeitos da engine, pelo
  nome (separação de cores, linhas de vídeo ou vinheta). Não é o GLSL do mod: um nome desconhecido não desenha nada e deixa um `WARN`.

Um script que estoura o tempo três vezes seguidas é desligado; um estouro só pula aquela chamada.

### Mods da Codename Engine

Personagens e cenários em XML (`data/characters`, `data/stages`), strumlines com vários personagens e os scripts `.hx` de `songs/`,
`songs/<música>/scripts/`, `data/stages/` e `data/events/` são acompanhados uma vez, na carga: viram mudanças com hora marcada. Valem sprites,
tweens, timers, câmeras, textos, `FlxBar`, `modchart`, `health`, sons, as peças do HUD e os eventos do chart,
com compasso diferente de 4/4 (`Time Signature Change`) e `Camera Position` com curva ou somada.

**`modchart`.** Posição, opacidade, giro, tamanho, `xmod`/`xmod0`..`3` (velocidade), `confusion`, `drunk`, `tipsy`, `bounce` e `beat` (com `x`, `y` ou `z` no fim),
`drunkspeed`, `tipsyspeed` e os `offset` deles, nas mesmas contas da biblioteca do mod. Uma pista que a música não tem (`x4` em quatro teclas) é ignorada sem aviso. O que
não tem equivalente sai numa linha só, com `WARN`.

**Música que recomeça.** `Conductor.songPosition = 0` num script faz a música voltar, com notas, cenário e áudio juntos; os pontos e a vida ficam. Se o script nunca deixa a
música acabar, ela dá voltas até o jogador sair. `"loop": {"times": 2}` na música, em `gimmicks.json`, limita as voltas e deixa a última chegar ao fim.

**A cada quadro.** `update()` e `postUpdate()` também são acompanhados na carga. O que lê precisão, erros, pontos, combo, vida ou a câmera roda durante
a partida, numa thread à parte com um mundo só dela; o jogo nunca espera por ela. Limites: um script que passa de 8 mil contas por quadro 20 vezes, ou
30 quadros seguidos acima de 12 ms, é desligado com um `[codename] WARN` e a música segue. De volta só vêm vida, fim da música, sons, câmera,
barras, textos, `modchart`, sprites, quem toca cada lado (`player.cpu`, `cpu.cpu`), `canDie`, a força dos shaders e o recomeço da música.

**Teclas.** `FlxG.keys.justPressed/pressed/justReleased` e `controls` chegam ao script durante a partida: só as teclas que o texto dele pergunta, por essa
mesma thread. Enter, Esc, Backspace, R, F1 e F11 ficam com a engine. O que uma mecânica daqui já faz (`replaces`, `typing`) não conta. Sai uma linha
`[codename] ... teclas= ação=repassadas`, e um `WARN` só para um nome de tecla desconhecido. Um sprite que
uma tecla faz surgir, mover ou sumir aparece na partida (até 48 de uma vez e 96 MB; a imagem é aberta noutra thread, e uma que falta dá um `WARN` só). Recomeçar ou sair os tira da tela e da placa.

**Shaders.** O GLSL do mod não é executado. Pelo nome, um shader de câmera vira um destes, igual nos dois backends: aberração cromática, linhas de
vídeo, tubo (`monitor`, `crt`...), vinheta, preto e branco, Game Boy, `blur`, `heatwave`, `heatwave1`, `glitch`/`glitch1`/`missingno`, `snow`, `fireflies`. `adjustColor` vale na câmera e
num personagem ou sprite. `inst.amplitude` é o volume da música naquele instante. A aberração com "pincushion" no código entorta a imagem nas bordas, a neve lê do texto do shader
quantos flocos, a que velocidade e de onde caem, e os vaga-lumes seguem as rotas do original. As partículas andam com o relógio da música: param na pausa e estão no mesmo
lugar a cada vez que se toca. O Game Boy são os 4 verdes; `"shaders": {"gameboy": {"dither": true}}` em `gimmicks.json` junta o pontilhado.
No mesmo lugar, pelo nome do shader: `"curve": 0.8` entorta a imagem como um tubo por trás das linhas de vídeo (`0` a tira de um que já entorta), e
`"layer": "behind"` ou `"front"` diz se uma partícula fica atrás dos personagens. Sem isso, vale a ordem em que o mod a põe na cena. Se a placa recusar estes efeitos, o
jogo avisa uma vez e usa os simples, ou nenhum.

- *Num sprite, personagem ou tipo de nota* (`sprite.shader`, `note.shader`): `desat`, `heatwave1`, `aberration` e `missingno` valem só nele. Se a placa
  não aceitar o efeito, o sprite sai sem ele.
- *Na câmera do HUD* (`camHUD.addShader`, `FlxG.game.addShader`): o efeito cobre também setas, barra e textos. O mesmo shader em `camGame` e em `camHUD`
  é uma passada só. Um que o mod põe **só** no HUD vale nas áreas das peças do HUD (até 8 retângulos), com o cenário que está logo atrás delas; o resto da tela fica como está.
  Preto e branco vale exatamente nas peças.

O log diz `[shader] ... aproximados=` com a diferença, ou `[shader] WARN` quando não há equivalente.

**Telas.** `GameOverSubstate.script` e `PauseSubState.script` valem. Os estados de `data/states/` não são executados. No lugar deles a engine tem telas próprias
(semanas, loja, músicas, fichas, mapa, créditos e uma conversa), que usam os textos, preços e arte do mod: em Mods, escolha o mod e aperte M. Elas existem para quem tem
`data/screens.json` (do mod ou do overlay):

```json
{"title": "Meu mod", "font": "fonte.ttf", "music": "menu", "back": "menus/fundo", "difficulty": "hard", "earn": 270,
 "weeks": {"folder": "data/weeks/weeks", "art": {"image": "menus/story/{}", "prefix": "{}0"}, "music": "menu",
           "list": [{"id": "Semana1", "name": "Um", "owned": true}, {"id": "Semana2", "name": "Dois", "after": "ultima-musica"}, {"id": "Oculta", "hidden": true}]},
 "shop": {"items": "data/shop/items", "lines": "data/shop/shopText.json", "art": {"image": "shop/{}/item"}, "keeper": {"image": "menus/shop/vendedor", "prefix": "Idle"},
          "bubble": "ui/fala", "panel": "ui/caixa", "gifts": {"1Item": {"weeks": ["Semana2"]}}},
 "songs": {"list": "data/shop/songsList.txt", "art": {"image": "menus/freeplay/{}", "prefix": "{}"}, "unknown": {"image": "menus/freeplay/unknown"}},
 "dex": {"folder": "images/pokedex", "frame": "menus/pokedex/boxes", "page": "menus/pokedex/altBG", "reveal": "finish", "songs": {"1": "musica-que-revela"}}}
```

Quatro partes são opcionais; sem elas, a tela não aparece:

```json
{"shop": {"sell": {"rate": 0.5}},
 "credits": {"file": "data/config/credits.xml", "music": "creditos", "back": "menus/fundo", "people": [{"name": "Eu", "about": "O overlay", "url": "https://..."}]},
 "encounter": {"name": "Vendedor", "after": "ultima-musica", "art": {"image": "menus/vendedor", "prefix": "Parado"}, "asking": {"image": "menus/vendedor", "prefix": "Oferece"},
               "panel": "ui/caixa", "lines": ["Ola.", "Quer um jogo?"], "yes": "Boa sorte.", "no": "Ate mais.", "yesSound": "sim", "noSound": "nao", "gift": {"weeks": ["Semana2"]}},
 "map": {"image": "mapa/ilha", "under": "mapa/mar", "music": "ilha", "panel": "ui/caixa", "tile": 16, "zoom": 3.75, "bounds": [16, 35, 400, 320], "start": [12, 9], "speed": 4,
         "hero": {"image": "mapa/heroi", "frame": [16, 16], "lift": 4, "down": [1, 0, 1, 2], "side": [7, 6], "up": [4, 3, 4, 5], "fps": 9},
         "walls": [[3, 4, 1, 13]],
         "spots": [{"at": [10, 2, 2, 2], "step": true, "open": "weeks"}, {"at": [15, 15, 1, 1], "open": "shop"}, {"at": [13, 7, 1, 1], "text": "Uma placa"},
                   {"at": [20, 12, 1, 1], "step": true, "week": "Oculta", "sound": "porta", "wait": 5}]}}
```

- `reveal`: quando a ficha se abre. `finish` (o padrão) ao terminar a música dela, `unlock` ao ter a música, `always` sempre.
- `sell`: vende de volta, por `rate` do preço pago, o que foi comprado ali. O que o item abriu se fecha, menos a música já terminada ou o que se tem por outro caminho.
- `encounter`: alguém que aparece uma vez, depois de `after`, com uma pergunta. Quem recusa pode voltar a ele pelo menu. `gift` é o que o sim dá.
- `map`: medidas em casas de `tile` pontos; `at` e `walls` são `[x, y, largura, altura]`. Anda-se com as setas ou WASD. Um lugar com `step` acontece ao pisar; sem ele, é uma parede que
  responde ao Enter. `open` é `weeks`, `shop`, `songs`, `dex`, `talk`, `credits` ou `options` (as opções da engine; ao sair delas
  volta-se para o mesmo lugar do mapa).
- `credits`: `file` é o XML de créditos da Codename (`<credit name= desc= url=>`, com `<menu name=>` como título de grupo) ou um JSON com uma lista igual a `people`; os de `people`
  vêm depois. Sem nenhum nome a tela abre e diz isso. Um endereço só abre no navegador com Enter, e só se for `https`.

- `{}` é o id do que se mostra. `earn` é o dinheiro de uma música com 100% de precisão; terminar uma música também a abre na lista.
- O progresso (dinheiro, músicas, semanas) fica em `mod-progress.json`, na pasta de configuração, com cópia de segurança. Recordes de antes já contam como músicas abertas.
- Sem uma imagem fica um quadro no lugar; um item que não se lê sai da vitrine; sem o arquivo, ou com ele estragado, o mod fica sem menu e o resto segue
  (`[hub] WARN`). As músicas estão sempre no Freeplay.
- Uma música aberta por estas telas volta para a tela de onde saiu, no fim ou ao desistir, nos dois backends.

**Bibliotecas nativas** (`.ndll`, `.dll`) nunca são carregadas nem executadas, em nenhum sistema. Ao abrir a música sai
`[mods] WARN mod= biblioteca nativa= função= onde= motivo= ação=`. Uma função que não faz falta vai em `"native": {"funcao": "o que acontece no lugar"}`, no
`gimmicks.json`: sai a mesma linha, sem `WARN`. Para conferir o que um mod pede e o que veio na pasta dele:

```sh
grep -rn "NdllUtil.getFunction(" mods/<pasta> --include=*.hx
find mods/<pasta> -iname '*.ndll' -o -iname '*.dll'
```

No Codename Lullaby v1.0 o primeiro acha uma linha só, `ndllexample_set_windows_transparent` em `data/global.hx`: ela deixa a janela transparente no Windows,
a Monochrome a chama duas vezes, e só com a opção `monochromeWindow`, desligada de fábrica. O segundo não acha nada, porque o instalador descarta esses
arquivos. O nome do arquivo dentro do ZIP não foi conferido.

O que o `update()` do mod faz com a tecla de esquiva ou com o teclado vai em `data/gimmicks.json` (do mod ou do overlay):

```json
{"replaces": ["data/scripts/pendulum", "digite"],
 "fixes": {"songs/musica/scripts/a": [["1104, 11050:", "1104, 1105:"]]},
 "songs": {"musica": {"pendulum": {"fromStep": 0, "everyBeats": 2, "window": 0.2, "start": 1.5, "max": 2, "loss": 0.15,
                                   "art": {"image": "UI/pendulo", "prefix": "Pendulo", "scale": 1.3}},
           "typing": {"call": "digite", "words": "data/textos.json#palavras", "seconds": 6, "loss": 0.3},
           "cold": {"rise": 1.35, "uses": 8}, "limit": {"call": "sobe", "add": 0.35}, "extraKey": {"harm": 0.2},
           "roles": {"default": {"set": {"asMX": false}}, "mx": {"line": 0, "set": {"asMX": true}}}}},
 "still": ["songs/utilidades"],
 "hud": {"bar": "customHealthBar", "player": "iconBF", "opponent": "iconDAD", "flip": "FlipIcons", "art": "UI/base/healthBar", "margin": "setMarginColor"}}
```

- `replaces`: scripts (sem `.hx`) e funções que a engine não roda, porque a mecânica daqui já os faz. `fixes`: trocas no texto de um script.
- `pendulum`: apertar a esquiva no meio do balanço. `typing`: escrever a palavra que o evento `HScript Call` pede. `cold`: o frio que a esquiva afasta.
  `limit`: a vida mínima que sobe a cada chamada. `extraKey`: as notas da quinta tecla viram janelas de esquiva.
- `roles`: com quem se joga. Cada um é uma dificuldade a mais no Freeplay (`mx-hard`): `line` é a strumline que passa a ser a do jogador, `set` as variáveis
  que a tela de escolha do mod deixaria, `noPendulum` tira o pêndulo. `"default"` é a música como ela é.
- `hud`: os nomes que o mod dá às peças do HUD dele (`bar`, `frame`, `player`, `opponent`, `flip`, `colors`, `playerColor`, `opponentColor`) e às funções das margens da janela
  (`margin`, `marginPulse`); `art` é a imagem da moldura. `still`: scripts cujo `update()` não precisa rodar na partida.
- Imagem que falta: `[gimmick] WARN` e um desenho simples; a regra continua. Com as mecânicas desligadas em Options, nada disto acontece.

### Memória da placa

Uma música que não cabe com folga carrega e descarrega as imagens ao longo dela, em tamanho original. "Com folga" é três quartos do que sobra na placa,
descontados os outros programas e o que a sessão já tem nela, e nunca mais que 700 MB. De 350 MB para cima isso também acontece se poupar pelo menos um quarto
do peso. A memória da placa vem do `nvidia-smi` (NVIDIA) ou do `sysfs` (AMD no Linux); sem resposta, valem só os 700 MB.

Quem vai por partes deixa uma linha `[vram] cena= streaming= motivo= peso= cabem= sessão= placa=`; `MOONLUA_GPU_DEBUG=1` a mostra em todas, com o pico de cada cena.
`MOONLUA_VRAM_MB=1500` impõe um teto, para testar. `MOONLUA_STREAM=0` carrega tudo de uma vez e `MOONLUA_STREAM=1` vai sempre por partes.
