# mods/

Coloque cada mod numa pasta própria: `mods/<nome-do-mod>/`. O que estiver no mod
substitui o arquivo de mesmo caminho em `assets/` (ex.: `mods/MeuMod/images/foo.png`
vence `assets/images/foo.png`).

```
mods/
  pack.json                 (opcional) ordem/ativação, se não houver modsList.txt
  MeuMod/
    pack.json               {"name": "...", "description": "...", "color": [r,g,b], "restart": false, "runsGlobally": false}
    data/  songs/  images/  stages/
    scripts/                scripts globais (.lua roda no sandbox; .hx/.hxc são reconhecidos e ignorados)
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

O jogo do mod nunca é executado. Do pacote saem só os assets (`.json .xml .txt .png .ogg .wav .mp4 .webm .lua .hx .hxc
.frag .vert .ttf .otf`); `.exe`, `.dll`, `.ndll`, `.so` e parecidos são descartados, também quando vêm com outra
extensão. Um `meta.json` diz de onde ele veio. O que o mod fazia no código do executável não vem junto.

### Mods com link externo (Google Drive, MediaFire...)

O jogo mostra os links. Um arquivo do MediaFire é baixado e instalado com Enter; se o site pedir verificação, recusar ou mudar
a página, o link abre no navegador, como os dos outros sites. Depois de baixar por lá, aperte **I** (importar arquivo local): aparecem os
pacotes de `import/` (na pasta do jogo), os soltos em `mods/` e os da pasta de downloads. Tab deixa digitar outro caminho.

## Overlay: mudanças que sobrevivem à reinstalação

`mods/.overlay/<pasta do mod>/<mesmo caminho>` vence o arquivo do mod e nunca é apagado ao atualizar (só ao apagar o mod). É onde ficam os
arquivos da engine para um mod: `data/songs/<música>/encounters.json`, `data/notekinds.json`, `data/eventhooks.json`,
`data/songcast.json`, `data/modifiers.json`, `data/videos.json`, `data/gimmicks.json`, `data/hud.json` e `data/screens.json`. Também aceita Lua: `stages/<cenário>.lua`, `custom_events/<Evento>.lua`.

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
Psych, NightmareVision, Desconhecida) sai do conteúdo da pasta e só informa.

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
tweens, timers, câmeras, textos, `FlxBar`, `modchart` (posição, opacidade, giro, tamanho), `health`, sons, as peças do HUD e os eventos do chart,
com compasso diferente de 4/4 (`Time Signature Change`) e `Camera Position` com curva ou somada.

**A cada quadro.** `update()` e `postUpdate()` também são acompanhados na carga. O que lê precisão, erros, pontos, combo, vida ou a câmera roda durante
a partida, numa thread à parte com um mundo só dela; o jogo nunca espera por ela. Limites: um script que passa de 8 mil contas por quadro 20 vezes, ou
30 quadros seguidos acima de 12 ms, é desligado com um `[codename] WARN` e a música segue. De volta só vêm vida, fim da música, sons, câmera,
barras, textos, `modchart`, quem toca cada lado (`player.cpu`, `cpu.cpu`), `canDie` e a força dos shaders.

**Teclas.** `FlxG.keys.justPressed/pressed/justReleased` e `controls` chegam ao script durante a partida: só as teclas que o texto dele pergunta, por essa
mesma thread. Enter, Esc, Backspace, R, F1 e F11 ficam com a engine. O que uma mecânica daqui já faz (`replaces`, `typing`) não conta. Sai uma linha
`[codename] ... teclas= ação=repassadas`, e um `WARN` só para um nome de tecla desconhecido. Sprites que uma tecla faz surgir ou mexer não voltam para a tela.

**Shaders.** O GLSL do mod não é executado. Pelo nome, um shader de câmera vira um destes, igual nos dois backends: aberração cromática, linhas de
vídeo, vinheta, preto e branco, Game Boy, `blur`, `heatwave`, `heatwave1`, `glitch`/`glitch1`/`missingno`, `snow`, `fireflies`. `adjustColor` vale na câmera e
num personagem ou sprite. `inst.amplitude` é o volume da música naquele instante.

- *Num sprite, personagem ou tipo de nota* (`sprite.shader`, `note.shader`): `desat`, `heatwave1`, `aberration` e `missingno` valem só nele. Se a placa
  não aceitar o efeito, o sprite sai sem ele.
- *Na câmera do HUD* (`camHUD.addShader`, `FlxG.game.addShader`): o efeito cobre também setas, barra e textos. O mesmo shader em `camGame` e em `camHUD`
  é uma passada só. Um que o mod põe **só** no HUD cobre a tela inteira, porque o HUD não tem imagem própria.

O log diz `[shader] ... aproximados=` com a diferença, ou `[shader] WARN` quando não há equivalente.

**Telas.** `GameOverSubstate.script` e `PauseSubState.script` valem. Os estados de `data/states/` não são executados. No lugar deles a engine tem quatro telas
(semanas, loja, músicas e fichas), que usam os textos, preços e arte do mod: em Mods, escolha o mod e aperte M. Elas existem para quem tem
`data/screens.json` (do mod ou do overlay):

```json
{"title": "Meu mod", "font": "fonte.ttf", "music": "menu", "back": "menus/fundo", "difficulty": "hard", "earn": 270,
 "weeks": {"folder": "data/weeks/weeks", "art": {"image": "menus/story/{}", "prefix": "{}0"}, "music": "menu",
           "list": [{"id": "Semana1", "name": "Um", "owned": true}, {"id": "Semana2", "name": "Dois", "after": "ultima-musica"}, {"id": "Oculta", "hidden": true}]},
 "shop": {"items": "data/shop/items", "lines": "data/shop/shopText.json", "art": {"image": "shop/{}/item"}, "keeper": {"image": "menus/shop/vendedor", "prefix": "Idle"},
          "bubble": "ui/fala", "panel": "ui/caixa", "gifts": {"1Item": {"weeks": ["Semana2"]}}},
 "songs": {"list": "data/shop/songsList.txt", "art": {"image": "menus/freeplay/{}", "prefix": "{}"}, "unknown": {"image": "menus/freeplay/unknown"}},
 "dex": {"folder": "images/pokedex", "frame": "menus/pokedex/boxes", "page": "menus/pokedex/altBG", "songs": {"1": "musica-que-revela"}}}
```

- `{}` é o id do que se mostra. `earn` é o dinheiro de uma música com 100% de precisão; terminar uma música também a abre na lista.
- O progresso (dinheiro, músicas, semanas) fica em `mod-progress.json`, na pasta de configuração, com cópia de segurança. Recordes de antes já contam como músicas abertas.
- Sem uma imagem fica um quadro no lugar; um item que não se lê sai da vitrine; sem o arquivo, ou com ele estragado, o mod fica sem menu e o resto segue
  (`[hub] WARN`). As músicas estão sempre no Freeplay.
- No build macroquad, uma música aberta por estas telas volta para o Freeplay no fim. No `wgpu-backend`, volta para a tela de onde saiu.

**Bibliotecas nativas** (`.ndll`, `.dll`) nunca são carregadas nem executadas, em nenhum sistema. Ao abrir a música sai
`[mods] WARN mod= biblioteca nativa= função= onde= motivo= ação=`. Para conferir o que um mod pede e o que veio na pasta dele:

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
