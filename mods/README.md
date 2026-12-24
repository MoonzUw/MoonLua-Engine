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

## Baixar mods pelo jogo

Menu principal → **Mods** → **Tab** (ou o botão "Baixar mods"). Lista a categoria "Mod Folders" do GameBanana, 15 por
página: Cima/Baixo (ou mouse) escolhe, Esq/Dir muda de página, Tab busca pelo nome, Enter baixa, Esc cancela o download
ou volta. O mod entra ativo e a pasta ganha um `.moonlua-meta.json` (id e versão), usado para mostrar INSTALADO ou
ATUALIZAR. Atualizar troca a pasta inteira: mudanças feitas à mão nela se perdem.

- O download é feito pelo próprio jogo (HTTPS nativo). Não precisa de conta nem chave.
- Só `.zip`. Arquivos `.7z` e `.rar` aparecem marcados e precisam ser extraídos à mão.
- O pacote é extraído em `mods/.staging/` e só depois vai para `mods/<nome>/`. Caminhos com `..`, absolutos ou links
  recusam o pacote inteiro. Pastas que não vieram do downloader nunca são substituídas.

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
