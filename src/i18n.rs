//! Textos das telas em inglês. O código escreve em português; quem desenha passa o texto por [`t`], que o troca se
//! [`Language::current`] for outro. Sem entrada na tabela, fica o português: nunca some nem aparece uma chave crua.
//!
//! Frases com números ou nomes no meio (respostas do servidor do modo online, erros de download) passam por [`phrase`], que
//! acha o molde delas em [`PATTERNS`]. Frases curtas do próprio código usam [`crate::settings::tr`] nos pedaços.

use crate::settings::Language;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

/// `(português, inglês)`.
const TABLE: &[(&str, &str)] = &[
    // Menu principal e a lista simples de músicas.
    ("Setas/WASD: navegar | Enter: escolher | Esc: voltar", "Arrows/WASD: move | Enter: select | Esc: back"),
    ("Aperte ENTER para começar", "Press ENTER to Begin"),
    ("medalhas no", "medals on"),
    ("feito em rust", "made in rust"),
    ("sem garbage collector", "no garbage collector"),
    ("agora nativo", "now native"),
    ("agora com lua", "now with lua"),
    // Story Mode.
    ("Nenhuma semana em data/levels/", "No weeks in data/levels/"),
    ("Nenhuma musica desta semana em assets/songs/", "None of this week's songs are in assets/songs/"),
    ("Cima/Baixo: semana | Esq/Dir: dificuldade | Enter: jogar | Esc: voltar", "Up/Down: week | Left/Right: difficulty | Enter: play | Esc: back"),
    // Conta e medalhas do Newgrounds.
    ("Newgrounds desligado: entre por LOGIN IN NG, no Options.", "Newgrounds is off: sign in with LOGIN IN NG, in Options."),
    ("Voce ainda nao entrou no Newgrounds (Options).", "You have not signed in to Newgrounds yet (Options)."),
    ("Conectando ao Newgrounds...", "Connecting to Newgrounds..."),
    ("Aguardando login no navegador...", "Waiting for the browser sign-in..."),
    ("Voce saiu do Newgrounds.", "You signed out of Newgrounds."),
    ("O navegador nao abriu: use o link mostrado no terminal.", "The browser did not open: use the link shown in the terminal."),
    ("Login falhou: resposta inesperada do site.", "Sign-in failed: unexpected answer from the site."),
    ("Login cancelado no site.", "Sign-in cancelled on the site."),
    ("O login nao foi feito a tempo.", "The sign-in took too long."),
    ("A sessao terminou: entre de novo.", "The session ended: sign in again."),
    ("Sem conexao com o Newgrounds: tentando de novo.", "No connection to Newgrounds: trying again."),
    ("Este ID nao existe no projeto do Newgrounds.", "This ID does not exist in the Newgrounds project."),
    ("Sem detalhes do site ainda.", "No details from the site yet."),
    ("o servidor do jogo nao assinou o pedido", "the game server did not sign the request"),
    ("o servidor do jogo ainda nao assina medalhas", "the game server does not sign medals yet"),
    ("resposta inesperada", "unexpected answer"),
    ("fila cheia", "queue full"),
    ("erro sem mensagem", "error without a message"),
    ("SEM MUSICAS", "NO SONGS"),
    ("sem easy: usa outro .json", "no easy: uses another .json"),
    ("sem normal: usa outro .json", "no normal: uses another .json"),
    ("sem hard: usa outro .json", "no hard: uses another .json"),
    ("sem chart: chart demo", "no chart: demo chart"),
    ("Inst.ogg (sem Voices)", "Inst.ogg (no Voices)"),
    ("sem audio: relogio de fallback", "no audio: fallback clock"),
    ("Cima/Baixo: musica | Esq/Dir: dificuldade | Enter: jogar | F5: recarregar | Esc: voltar", "Up/Down: song | Left/Right: difficulty | Enter: play | F5: reload | Esc: back"),
    // Partida.
    ("R para tentar de novo | Esc para voltar", "R to retry | Esc to quit"),
    ("Enter: continuar | R: pular", "Enter: continue | R: skip"),
    ("ATAQUE", "ATTACK"),
    ("ESQUIVA", "DODGE"),
    ("ESQUIVE!", "DODGE!"),
    ("NAO APERTE!", "DON'T PRESS!"),
    ("ESQUIVOU!", "DODGED!"),
    ("ACERTOU!", "HIT!"),
    ("ESPACO", "SPACE"),
    ("SHIFT ESQ", "LEFT SHIFT"),
    ("SHIFT DIR", "RIGHT SHIFT"),
    ("CTRL ESQ", "LEFT CTRL"),
    ("CTRL DIR", "RIGHT CTRL"),
    // Mods.
    ("Mod apagado. Os recordes dele ficam guardados.", "Mod deleted. Its records are kept."),
    ("Nao foi possivel apagar este mod (o motivo esta no terminal).", "Could not delete this mod (the reason is in the terminal)."),
    ("A pasta mods/ global nao pode ser apagada daqui.", "The global mods/ folder cannot be deleted here."),
    ("Nao foi possivel gravar mods.json: a mudanca vale so ate fechar o jogo.", "Could not write mods.json: the change lasts until you close the game."),
    ("Este mod ja esta no limite da lista de prioridade.", "This mod is already at the end of the priority list."),
    ("mods/ (pasta global)", "mods/ (global folder)"),
    ("Baixar mods (Tab)", "Get mods (Tab)"),
    ("Apagar (Del)", "Delete (Del)"),
    ("Menus do mod (M)", "Mod menus (M)"),
    ("Ative o mod para abrir os menus dele.", "Turn the mod on to open its menus."),
    ("Os menus deste mod nao abriram (o motivo esta no terminal). As musicas estao no Freeplay.", "This mod's menus did not open (the reason is in the terminal). The songs are in Freeplay."),
    ("Nao foi possivel abrir o navegador.", "Could not open the browser."),
    ("Nao foi possivel gravar o progresso (o motivo esta no terminal).", "Could not save the progress (the reason is in the terminal)."),
    ("As musicas desta semana nao estao na pasta do mod.", "This week's songs are not in the mod folder."),
    ("Musica trancada: termine a semana dela ou compre na loja.", "Locked: finish its week or buy it in the shop."),
    ("Esta musica nao esta na pasta do mod.", "This song is not in the mod folder."),
    ("Nao ha nada aqui agora.", "There is nothing here right now."),
    ("So se vende o que foi comprado aqui.", "Only items bought here can be sold."),
    ("Termine a musica deste personagem para ver a ficha.", "Finish this character's song to see the entry."),
    ("Nenhum mod encontrado", "No mods found"),
    ("Aperte Tab para baixar, ou coloque cada mod numa pasta em mods/", "Press Tab to download, or put each mod in a folder inside mods/"),
    (
        "Cima/Baixo: escolher | Enter: ativar/desativar | Esq/Dir: prioridade (o de cima vence) | Del: apagar | Tab: baixar | Esc: voltar",
        "Up/Down: choose | Enter: on/off | Left/Right: priority (the top one wins) | Del: delete | Tab: download | Esc: back",
    ),
    ("Apagar este mod do disco?", "Delete this mod from disk?"),
    ("Os recordes e os ajustes ficam guardados e voltam se ele for instalado de novo.", "Records and tweaks are kept, and come back if you install it again."),
    ("Nao", "No"),
    ("Apagar", "Delete"),
    // Navegador do GameBanana.
    (
        "Enter: baixar | Esq/Dir: pagina | Tab: buscar | C: categoria | O: ordem | I: importar arquivo local | F5: atualizar | Esc: voltar",
        "Enter: download | Left/Right: page | Tab: search | C: category | O: order | I: import local file | F5: refresh | Esc: back",
    ),
    ("Cima/Baixo: escolher | Enter: baixar, abrir o link ou importar | Esc: voltar a lista", "Up/Down: choose | Enter: download, open the link or import | Esc: back to the list"),
    ("Enter: importar | Tab: digitar o caminho de um pacote | Esc: voltar", "Enter: import | Tab: type the path of a package | Esc: back"),
    ("Caminho de um .zip, .7z, .rar ou da pasta do jogo | Enter: importar | Esc: desistir", "Path of a .zip, .7z, .rar or the game folder | Enter: import | Esc: cancel"),
    ("Digite o nome do mod | Enter: buscar | Esc: desistir", "Type the mod name | Enter: search | Esc: cancel"),
    ("Cima/Baixo: escolher | Esq/Dir: pagina | Tab: buscar | Esc: cancelar o download", "Up/Down: choose | Left/Right: page | Tab: search | Esc: cancel the download"),
    ("Buscar mods (Tab)", "Search mods (Tab)"),
    ("Este mod so tem links: baixe por um deles e depois importe o arquivo.", "This mod only has links: download from one of them, then import the file."),
    ("Preparando o download...", "Preparing the download..."),
    ("Lendo o pacote...", "Reading the package..."),
    ("Nenhum pacote em import/ nem nos downloads. Tab: digitar o caminho.", "No package in import/ or in your downloads. Tab: type the path."),
    ("Procurando o link direto no MediaFire...", "Looking for the direct MediaFire link..."),
    ("Nao achei um pacote nem um jogo nesse caminho (use o caminho inteiro).", "No package or game at that path (use the full path)."),
    ("Digite pelo menos 2 letras.", "Type at least 2 letters."),
    ("Cancelando...", "Cancelling..."),
    ("Este mod ja esta instalado e atualizado.", "This mod is installed and up to date."),
    ("Procurando os arquivos do mod...", "Looking for the mod files..."),
    ("Nenhum pacote encontrado", "No package found"),
    ("Carregando...", "Loading..."),
    ("Nada por aqui. Enter: tentar de novo", "Nothing here. Enter: try again"),
    ("ATUALIZAR", "UPDATE"),
    ("INSTALADO", "INSTALLED"),
    ("Importar arquivo local...", "Import a local file..."),
    ("Usa um pacote que voce ja baixou (.zip, .7z, .rar ou pasta do jogo)", "Uses a package you already downloaded (.zip, .7z, .rar or the game folder)"),
    ("SEM ANTIVIRUS", "NOT SCANNED"),
    ("FORMATO", "FORMAT"),
    ("FALTA PROGRAMA", "TOOL MISSING"),
    ("BLOQUEADO", "BLOCKED"),
    (
        "O site nao passou o antivirus (arquivo grande). So os assets sao usados; nenhum programa e executado.",
        "The site did not scan it (large file). Only the assets are used; no program is run.",
    ),
    ("Jogaveis", "Playable"),
    ("Executaveis", "Executables"),
    ("Pastas de mod", "Mod folders"),
    ("Pastas Psych", "Psych folders"),
    ("Pastas V-Slice", "V-Slice folders"),
    ("Pastas Codename", "Codename folders"),
    ("Outros", "Other"),
    ("Categorias antigas", "Old categories"),
    ("Tudo do FNF", "Everything FNF"),
    ("Mais baixados", "Most downloaded"),
    ("Novos", "New"),
    ("Atualizados", "Updated"),
    ("Mais curtidos", "Most liked"),
    // Modo online: menu e lobby.
    ("convidado", "guest"),
    ("conectando", "connecting"),
    ("desativado", "disabled"),
    ("convidado (local)", "guest (local)"),
    ("conectando (local)", "connecting (local)"),
    ("Cima/Baixo: linha | Esq/Dir: mudar | Enter: confirmar | Tab: amigos | Esc: voltar", "Up/Down: row | Left/Right: change | Enter: confirm | Tab: friends | Esc: back"),
    ("Cima/Baixo: linha | Esq/Dir: acao | Enter: confirmar | Tab: partidas | Esc: voltar", "Up/Down: row | Left/Right: action | Enter: confirm | Tab: matches | Esc: back"),
    ("Cima/Baixo: escolher | Enter: confirmar | Tab: amigos | Esc: sair da sala", "Up/Down: choose | Enter: confirm | Tab: friends | Esc: leave the room"),
    ("Digite, ou Cima/Baixo: letra e Dir: proxima | Enter: enviar | Esc: desistir", "Type, or Up/Down: letter and Right: next | Enter: send | Esc: cancel"),
    ("Com os dois prontos, a partida comeca sozinha.", "When both are ready, the match starts by itself."),
    ("Voce desistiu da partida.", "You gave up the match."),
    ("O codigo tem 6 letras ou numeros.", "The code has 6 letters or numbers."),
    ("Enviando...", "Sending..."),
    ("Aguarde o pedido anterior.", "Wait for the previous request."),
    ("Nada para jogar aqui: instale uma musica primeiro.", "Nothing to play here: install a song first."),
    ("A partida ja vai comecar. Esc: sair da sala.", "The match is about to start. Esc: leave the room."),
    ("Saia da sala para trocar de identidade.", "Leave the room to change your identity."),
    ("Falta entrar na conta: Options > LOGIN IN NG.", "You are not logged in: Options > LOGIN IN NG."),
    ("Crie uma partida antes de convidar.", "Create a match before inviting."),
    ("Sem recorde na musica escolhida em Criar partida.", "No record on the song picked in Create match."),
    ("Voce nao tem a musica deste desafio.", "You do not have the song of this challenge."),
    ("nenhuma musica instalada", "no song installed"),
    ("nenhuma semana completa", "no complete week"),
    ("Tipo", "Type"),
    ("Musica", "Song"),
    ("Semana", "Week"),
    ("Dificuldade", "Difficulty"),
    ("Modo", "Mode"),
    ("Sala", "Room"),
    ("Privada (so com codigo)", "Private (code only)"),
    ("Publica", "Public"),
    ("CRIAR SALA", "CREATE ROOM"),
    ("Enter: digitar", "Enter: type"),
    ("Entrar por codigo", "Join by code"),
    ("Todos", "All"),
    ("Todas", "All"),
    ("Salas", "Rooms"),
    ("So com vaga", "With a free slot"),
    ("Newgrounds (sem login)", "Newgrounds (not logged in)"),
    ("Convidado", "Guest"),
    ("em uma sala", "in a room"),
    ("quer ser seu amigo", "wants to be your friend"),
    ("PREPARE-SE", "GET READY"),
    ("CANCELAR PRONTO", "NOT READY"),
    ("ESTOU PRONTO", "I'M READY"),
    ("Aguardando outro jogador...", "Waiting for another player..."),
    ("O rival ainda esta tocando a ultima partida.", "The rival is still playing the last match."),
    (
        "Seu nick esta em uso em outra sessao neste servidor. Nova tentativa automatica em instantes.",
        "Your nick is in use in another session on this server. Trying again shortly.",
    ),
    ("Este servidor ve seu nick e id do Newgrounds. Enter: voltar a ser convidado.", "This server sees your Newgrounds nick and id. Enter: be a guest again."),
    (
        "Enter: mostrar seu nick e id do Newgrounds. A sessao e as chaves nunca saem do jogo.",
        "Enter: show your Newgrounds nick and id. The session and the keys never leave the game.",
    ),
    ("Convidados nao tem lista de amigos: use a identidade do Newgrounds.", "Guests have no friends list: use your Newgrounds identity."),
    ("Rival: os dois tocam o mesmo lado; vence a maior pontuacao.", "Rival: both play the same side; the highest score wins."),
    ("Os arquivos da musica sao conferidos antes de entrar.", "The song files are checked before joining."),
    ("Sem pausa e sem Game Over: os dois tocam ate o fim.", "No pause and no Game Over: both play to the end."),
    ("Toda sala tem um codigo. As privadas nao aparecem na busca.", "Every room has a code. Private ones do not show up in the search."),
    ("CRIAR PARTIDA", "CREATE MATCH"),
    ("BUSCAR PARTIDAS", "FIND MATCHES"),
    ("Modo Online desativado", "Online mode is off"),
    ("Sem conexao: nenhuma sala para mostrar", "No connection: no rooms to show"),
    ("Nenhuma sala aberta agora", "No open rooms right now"),
    ("Nenhuma sala com estes filtros", "No rooms match these filters"),
    ("CODIGO DA SALA", "ROOM CODE"),
    ("SAIR DA SALA", "LEAVE ROOM"),
    ("Enter: digitar nick", "Enter: type a nick"),
    ("Voce", "You"),
    ("Adicionar", "Add"),
    ("Ninguem por aqui ainda", "Nobody here yet"),
    ("Convidar", "Invite"),
    ("Desafiar", "Challenge"),
    ("Aceitar", "Accept"),
    ("Recusar", "Decline"),
    // Modo online: por que está fora do ar.
    ("Modo Online desativado (online.enabled no settings.json).", "Online mode is off (online.enabled in settings.json)."),
    ("O servidor oficial ainda nao esta no ar. Para usar outro: online.server no settings.json.", "The official server is not up yet. To use another one: online.server in settings.json."),
    ("Endereco invalido em online.server: use https://", "Invalid address in online.server: use https://"),
    ("Servidor oficial indisponivel. Nova tentativa automatica em instantes.", "Official server unavailable. Trying again shortly."),
    ("Servidor local (127.0.0.1:8787) nao respondeu. Nova tentativa automatica em instantes.", "The local server (127.0.0.1:8787) did not answer. Trying again shortly."),
    ("O servidor de online.server nao respondeu. Nova tentativa automatica em instantes.", "The server in online.server did not answer. Trying again shortly."),
    ("Seu jogo tem uma versao antiga do modo Online. Atualize a MoonLua Engine.", "Your game has an old version of the Online mode. Update MoonLua Engine."),
    ("Este servidor usa uma versao do modo Online mais antiga que a do seu jogo.", "This server uses an older version of the Online mode than your game."),
    ("O servidor usa outra versao do modo Online.", "The server uses another version of the Online mode."),
    ("Versus em tempo real ainda nao esta implementado.", "Real-time Versus is not implemented yet."),
    ("Partida com a semana inteira ainda nao esta implementada.", "Full-week matches are not implemented yet."),
    // Modo online: respostas aos pedidos.
    ("Sem conexao com o servidor.", "No connection to the server."),
    ("O servidor encerrou a sessao do lobby.", "The server ended the lobby session."),
    ("Esta sala ja esta cheia.", "This room is already full."),
    ("Voce saiu da sala.", "You left the room."),
    ("Convite enviado.", "Invite sent."),
    ("Desafio enviado.", "Challenge sent."),
    ("Pedido de amizade enviado.", "Friend request sent."),
    ("Voce esta pronto.", "You are ready."),
    ("Voce nao esta mais pronto.", "You are no longer ready."),
    ("Aceito.", "Accepted."),
    ("Recusado.", "Declined."),
    ("Voce nao tem esta musica instalada.", "You do not have this song installed."),
    ("Sua copia desta musica nao tem essa dificuldade.", "Your copy of this song does not have that difficulty."),
    ("Nao foi possivel ler os arquivos da musica.", "Could not read the song files."),
    // Modo online: recusas do servidor.
    ("Valores fora dos limites.", "Values out of range."),
    ("Voce nao esta numa sala.", "You are not in a room."),
    ("Sala nao encontrada.", "Room not found."),
    ("Servidor indisponivel.", "Server unavailable."),
    ("Versao do protocolo diferente da deste servidor.", "The protocol version does not match this server."),
    ("Pedido invalido.", "Invalid request."),
    ("Sessao desconhecida.", "Unknown session."),
    ("Muitos pedidos.", "Too many requests."),
    ("Convidados nao tem amigos: use a identidade do Newgrounds.", "Guests have no friends: use your Newgrounds identity."),
    ("Servidor cheio. Tente mais tarde.", "Server full. Try again later."),
    ("Muitas sessoes deste endereco.", "Too many sessions from this address."),
    ("Os arquivos da musica sao diferentes.", "The song files are different."),
    ("A partida desta sala ja comecou.", "The match in this room has already started."),
    ("Esta partida ja acabou.", "This match is already over."),
    ("Ninguem com esse nick passou por aqui.", "Nobody with that nick has been here."),
    ("Voces ja sao amigos.", "You are already friends."),
    ("Pedido nao encontrado.", "Request not found."),
    ("Lista de amigos cheia.", "Friends list full."),
    ("Voces ainda nao sao amigos.", "You are not friends yet."),
    ("A caixa de entrada desse jogador esta cheia.", "That player's inbox is full."),
    ("O pedido demorou demais.", "The request took too long."),
    ("Pedido grande demais.", "Request too large."),
    // Partida Rival.
    ("Esperando o rival...", "Waiting for the rival..."),
    ("A contagem comeca junto nos dois jogos", "The countdown starts together in both games"),
    ("Esc de novo: desistir", "Esc again: give up"),
    ("O rival fica com a vitoria", "The rival takes the win"),
    ("saiu da partida", "left the match"),
    ("partida encerrada no servidor", "match closed on the server"),
    ("sem sinal", "no signal"),
    ("ESPERANDO O RIVAL TERMINAR...", "WAITING FOR THE RIVAL TO FINISH..."),
    ("VOCE VENCEU!", "YOU WIN!"),
    ("O RIVAL VENCEU", "THE RIVAL WINS"),
    ("EMPATE", "DRAW"),
    ("VOCE VENCEU: O RIVAL SAIU", "YOU WIN: THE RIVAL LEFT"),
    ("SEM O PLACAR FINAL DO RIVAL", "NO FINAL SCORE FROM THE RIVAL"),
    // Erros de download.
    ("Cancelado.", "Cancelled."),
    ("Tempo esgotado: o servidor nao respondeu.", "Timed out: the server did not answer."),
    ("Resposta inesperada do GameBanana.", "Unexpected answer from GameBanana."),
    ("Este mod nao tem arquivo para baixar.", "This mod has no file to download."),
    ("Este pacote so traz links. Baixe por um deles e use Importar arquivo local.", "This package only has links. Download from one of them and use Import a local file."),
    ("Bloqueado: o antivirus do GameBanana acusou este arquivo.", "Blocked: GameBanana's antivirus flagged this file."),
    ("O GameBanana ainda esta analisando este arquivo. Tente mais tarde.", "GameBanana is still scanning this file. Try again later."),
    ("Arquivo grande demais.", "File too large."),
    ("A tarefa parou de forma inesperada.", "The task stopped unexpectedly."),
    // Os motivos dentro deles.
    ("deste arquivo", "of this file"),
    ("sem extensao", "without extension"),
    ("nao e um .zip, .7z nem .rar", "not a .zip, .7z or .rar"),
    ("o programa do sistema nao conseguiu abri-lo", "the system tool could not open it"),
    ("link simbolico", "symbolic link"),
    ("pacote vazio ou protegido por senha", "empty or password-protected package"),
    ("dados comprimidos corrompidos", "corrupted compressed data"),
    ("cabecalho cortado", "truncated header"),
    ("arquivo cortado", "truncated file"),
    ("nao e um .zip completo", "not a complete .zip"),
    ("diretorio corrompido", "corrupted directory"),
    ("protegido por senha", "password protected"),
    ("metodo de compressao nao suportado", "unsupported compression method"),
    ("entrada corrompida", "corrupted entry"),
    ("zip64 corrompido", "corrupted zip64"),
    ("arquivo maior que o declarado", "file larger than declared"),
    ("arquivo corrompido (CRC)", "corrupted file (CRC)"),
    ("a pasta de destino nao esta vazia", "the destination folder is not empty"),
    ("nao achei a pasta assets/ do jogo", "the game's assets/ folder was not found"),
    ("nenhum asset para importar", "no assets to import"),
    ("e um jogo completo", "it is a full game"),
    ("sem pastas de conteudo", "no content folders"),
    ("varias pastas no pacote", "several folders in the package"),
    ("mods/.staging e um link", "mods/.staging is a link"),
    ("ja existe uma pasta com o nome deste mod em mods/", "mods/ already has a folder with this mod's name"),
    ("o site pediu uma verificacao humana", "the site asked for a human check"),
    ("o arquivo nao esta mais la", "the file is no longer there"),
    ("a pagina nao tem o botao de download", "the page has no download button"),
    ("o site recusou o pedido", "the site refused the request"),
    ("o site respondeu com erro", "the site answered with an error"),
    ("veio uma pagina no lugar do arquivo", "a page came instead of the file"),
    ("redirecionamento recusado", "redirect refused"),
    ("falha na negociacao", "handshake failed"),
    ("sem internet ou DNS fora do ar", "no internet or DNS down"),
    ("o proxy nao aceitou a conexao", "the proxy did not accept the connection"),
    ("endereco invalido", "invalid address"),
    ("a conexao falhou", "the connection failed"),
    ("o servidor recusou a conexao", "the server refused the connection"),
    ("sem internet", "no internet"),
    ("a conexao caiu no meio", "the connection dropped midway"),
    ("certificado fora da validade; confira a data do computador", "certificate out of date; check the computer's clock"),
    ("o certificado e de outro endereco", "the certificate is for another address"),
    ("certificado de origem desconhecida", "certificate from an unknown issuer"),
    ("certificado invalido", "invalid certificate"),
];

/// Frases com valores no meio, na ordem em que são tentadas. `{}` é copiado como veio (nome, número); `{t}` é traduzido também
/// (o motivo de um erro). A tradução usa os mesmos espaços, na mesma ordem.
const PATTERNS: &[(&str, &str)] = &[
    // Modo online.
    ("Muitos pedidos ao servidor. Aguarde {} s.", "Too many requests to the server. Wait {} s."),
    ("Sala {} criada.", "Room {} created."),
    ("Sua copia de {} e diferente da usada na sala.", "Your copy of {} is different from the one used in the room."),
    ("Voce entrou na sala de {}.", "You joined the room of {}."),
    // Newgrounds.
    ("Conectando como @{}...", "Connecting as @{}..."),
    ("Conectado como @{}", "Connected as @{}"),
    ("Login falhou: {t}", "Sign-in failed: {t}"),
    ("A medalha {} nao foi aceita: {t}", "Medal {} was not accepted: {t}"),
    ("Nao foi possivel ler as medalhas: {t}", "Could not read the medals: {t}"),
    ("{t}; desisti depois de {} tentativas", "{t}; gave up after {} tries"),
    ("{t} (codigo {})", "{t} (code {})"),
    ("Medalha {}", "Medal {}"),
    // Downloads.
    ("Falha de rede: {t}.", "Network error: {t}."),
    ("a conexao falhou ({})", "the connection failed ({})"),
    ("Conexao segura (TLS) recusada: {t}.", "Secure connection (TLS) refused: {t}."),
    ("Muitos pedidos ao GameBanana. Aguarde {} s.", "Too many requests to GameBanana. Wait {} s."),
    ("O GameBanana respondeu com erro HTTP {}.", "GameBanana answered with HTTP error {}."),
    ("Formato {t} nao suportado (.zip, .7z ou .rar).", "Format {t} not supported (.zip, .7z or .rar)."),
    ("Para abrir {}, instale o bsdtar (libarchive), o 7-Zip ou o unrar.", "To open {}, install bsdtar (libarchive), 7-Zip or unrar."),
    ("Download direto indisponivel: {t}.", "Direct download unavailable: {t}."),
    ("Download incompleto: {} de {} bytes.", "Incomplete download: {} of {} bytes."),
    ("Pacote recusado: caminho inseguro ({t}).", "Package refused: unsafe path ({t})."),
    ("Pacote .zip invalido: {t}.", "Invalid .zip package: {t}."),
    ("Nao parece um mod: {t}.", "It does not look like a mod: {t}."),
    ("Erro de disco: {t}.", "Disk error: {t}."),
    ("Lista incompleta ou guardada antes. {t}", "Incomplete or cached list. {t}"),
    ("{} mod(s) desta pagina ocultos pela classificacao de conteudo.", "{} mod(s) on this page hidden by the content rating."),
    ("Aberto no navegador: {}. Depois de baixar, use Importar arquivo local.", "Opened in the browser: {}. After downloading, use Import a local file."),
    ("Nao consegui abrir o navegador. Link: {}", "Could not open the browser. Link: {}"),
];

fn english(text: &str) -> Option<&'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| TABLE.iter().copied().collect()).get(text).copied()
}

/// `text` no idioma das telas; ele mesmo se não houver tradução.
pub fn t(text: &str) -> &str {
    match Language::current() {
        Language::Portuguese => text,
        Language::English => english(text).unwrap_or(text),
    }
}

/// Como [`t`], também para uma frase já montada com valores no meio. Procura molde a molde: é para quando o texto é criado, não
/// para cada quadro.
pub fn phrase(text: &str) -> Cow<'_, str> {
    match Language::current() {
        Language::Portuguese => Cow::Borrowed(text),
        Language::English => to_english(text, 0),
    }
}

/// `depth`: um motivo dentro de um erro dentro de um aviso, e nada além disso.
fn to_english(text: &str, depth: u8) -> Cow<'_, str> {
    if let Some(en) = english(text) {
        return Cow::Borrowed(en);
    }
    if depth > 3 {
        return Cow::Borrowed(text);
    }
    match PATTERNS.iter().find_map(|(pt, en)| fill(text, pt, en, depth)) {
        Some(s) => Cow::Owned(s),
        None => Cow::Borrowed(text),
    }
}

/// Pedaços fixos de um molde e, entre eles, se cada espaço é traduzido (`{t}`) ou não (`{}`).
fn pieces(pattern: &str) -> impl Iterator<Item = (&str, Option<bool>)> {
    let mut rest = Some(pattern);
    std::iter::from_fn(move || {
        let s = rest?;
        let next = [("{}", false), ("{t}", true)].into_iter().filter_map(|(mark, tr)| Some((s.find(mark)?, mark.len(), tr))).min();
        let Some((at, len, tr)) = next else {
            rest = None;
            return Some((s, None));
        };
        rest = Some(&s[at + len..]);
        Some((&s[..at], Some(tr)))
    })
}

/// `text` tem a forma de `pt`? Então, o mesmo em `en`.
fn fill(text: &str, pt: &str, en: &str, depth: u8) -> Option<String> {
    let mut values: Vec<Cow<str>> = Vec::new();
    let mut parts = pieces(pt);
    let (first, mut slot) = parts.next()?;
    let mut rest = text.strip_prefix(first)?;
    while let Some(translated) = slot {
        let (fixed, next) = parts.next()?;
        // O último pedaço tem de ser o fim do texto; os do meio, a primeira vez que aparecem.
        let at = if next.is_none() { rest.strip_suffix(fixed)?.len() } else { rest.find(fixed)? };
        let value = &rest[..at];
        if value.is_empty() {
            return None;
        }
        values.push(if translated { to_english(value, depth + 1) } else { Cow::Borrowed(value) });
        rest = &rest[at + fixed.len()..];
        slot = next;
    }
    if !rest.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut values = values.into_iter();
    for (fixed, slot) in pieces(en) {
        out.push_str(fixed);
        if slot.is_some() {
            out.push_str(&values.next()?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_has_both_languages_and_unknown_ones_stay() {
        let mut seen = std::collections::HashSet::new();
        for (pt, en) in TABLE {
            assert!(!pt.trim().is_empty() && !en.trim().is_empty() && pt != en && seen.insert(pt), "{pt}");
        }
        Language::English.apply();
        assert_eq!((t("ATAQUE"), t("Bopeebo"), t("")), ("ATTACK", "Bopeebo", ""));
        Language::Portuguese.apply();
        assert_eq!(t("ATAQUE"), "ATAQUE");
    }

    fn sources(files: &[&str]) -> String {
        files.iter().map(|f| std::fs::read_to_string(format!("{}/{f}", env!("CARGO_MANIFEST_DIR"))).expect("fonte")).collect()
    }

    const DOWNLOADS: [&str; 9] = ["archive", "import", "inflate", "install", "mediafire", "mod", "net", "unzip", "api"];
    const ONLINE: [&str; 9] = [
        "src/online_menu.rs", "src/online/mod.rs", "src/online/worker.rs", "src/online/verify.rs", "src/online/protocol.rs", "src/online/rival.rs", "src/rival_hud.rs",
        "examples/online_server/lobby.rs", "examples/online_server/http.rs",
    ];

    /// Uma chave que o código não escreve mais é uma tradução que nunca aparece.
    #[test]
    fn the_keys_are_the_texts_in_the_code() {
        let mut files: Vec<String> = ["menu", "play", "dialogue", "mechanics", "mods_menu", "mods_browser", "mod_hub", "story", "medals_menu", "newgrounds/mod", "newgrounds/worker", "newgrounds/medals"].iter().map(|f| format!("src/{f}.rs")).collect();
        files.extend(DOWNLOADS.iter().map(|f| format!("src/mod_download/{f}.rs")));
        files.extend(ONLINE.iter().map(|f| f.to_string()));
        let src = sources(&files.iter().map(String::as_str).collect::<Vec<_>>());
        let lost: Vec<_> = TABLE.iter().map(|x| x.0).filter(|pt| !src.contains(&format!("\"{pt}\""))).collect();
        assert!(lost.is_empty(), "{lost:?}");
        // Os moldes, com os nomes dos espaços do código trocados por `{}`.
        let plain = blank_slots(&src);
        let lost: Vec<_> = PATTERNS.iter().map(|x| x.0).filter(|pt| !plain.contains(&format!("\"{}\"", pt.replace("{t}", "{}")))).collect();
        assert!(lost.is_empty(), "{lost:?}");
        for (pt, en) in PATTERNS {
            let slots = |p| pieces(p).filter_map(|x| x.1).collect::<Vec<_>>();
            assert!(slots(pt) == slots(en) && !slots(pt).is_empty(), "{pt}");
        }
    }

    /// `{0}`, `{nick}` e `{:.2}` viram `{}`.
    fn blank_slots(src: &str) -> String {
        let mut out = String::with_capacity(src.len());
        let mut rest = src;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..=i]);
            rest = &rest[i + 1..];
            if let Some(end) = rest.find('}').filter(|e| rest[..*e].chars().all(|c| c.is_ascii_alphanumeric() || "_:.".contains(c))) {
                rest = &rest[end..];
            }
        }
        out + rest
    }

    /// O texto entre aspas logo depois de cada `mark`.
    fn after<'a>(src: &'a str, mark: &str) -> Vec<&'a str> {
        src.split(mark).skip(1).filter_map(|s| s.split_once('"').map(|x| x.0)).filter(|s| s.len() > 1).collect()
    }

    /// Quem escrever um erro novo sem a tradução dele para aqui.
    #[test]
    fn every_online_and_download_message_has_a_translation() {
        // Sem os testes de cada arquivo: lá há textos inventados.
        let code = |files: &[String]| -> String {
            files.iter().map(|f| sources(&[f])).map(|s| s.split("#[cfg(test)]").next().unwrap_or_default().to_owned()).collect()
        };
        let downloads = code(&DOWNLOADS.map(|f| format!("src/mod_download/{f}.rs")));
        let online = code(&ONLINE.map(str::to_owned));
        let mut all: Vec<String> = Vec::new();
        for (src, marks) in [
            (&downloads, &["#[error(\"", "BadZip(\"", "NotAMod(\"", "NeedsBrowser(\"", "Tls(\"", "UnsafePath(\"", "Io(\"", "Network(\"", "Unsupported(\""][..]),
            (&online, &["#[error(\"", "self.say(\"", "Err((\"request\", \"", "Err((RATE, \"", "Err((FULL, \"", "Reply::error(408, \""][..]),
        ] {
            all.extend(marks.iter().flat_map(|m| after(src, m)).map(str::to_owned));
        }
        // As recusas do servidor: `("código", "Mensagem.")`.
        let lobby = sources(&["examples/online_server/lobby.rs"]);
        let refusals: Vec<&str> = lobby.split("#[cfg(test)]").next().unwrap_or_default().split("\", \"").skip(1).filter_map(|s| s.split_once("\")").map(|x| x.0)).filter(|s| s.ends_with('.') && s.len() < 90).collect();
        assert!(refusals.len() > 12, "{refusals:?}");
        all.extend(refusals.into_iter().map(str::to_owned));
        // Por que está offline, e quem venceu.
        for (file, name) in [("src/online/mod.rs", "fn why("), ("src/online/rival.rs", "fn title(")] {
            let src = sources(&[file]);
            let body = src.split(name).nth(1).and_then(|s| s.split("\n    }\n").next()).unwrap_or_default();
            let found = after(body.split("\n}\n").next().unwrap_or_default(), "=> \"");
            assert!(found.len() > 5, "{file}: {found:?}");
            all.extend(found.into_iter().map(str::to_owned));
        }
        // `#[error("{0}")]` só repassa o texto de outro.
        all.retain(|s| s != "{0}" && s != "{}");
        assert!(all.len() > 80, "{}", all.len());
        // `GameBanana: {0}` é o texto do site, que já vem em inglês.
        let filled = |s: &str| blank_slots(s).replace("{}", "7");
        let missing: Vec<_> = all.iter().filter(|s| !s.starts_with("GameBanana: {") && to_english(&filled(s), 0) == filled(s)).collect();
        assert!(missing.is_empty(), "sem tradução: {missing:?}");
    }

    #[test]
    fn a_phrase_keeps_its_values_and_translates_the_reason() {
        let en = |s: &str| to_english(s, 0).into_owned();
        assert_eq!(en("Falha de rede: a conexao caiu no meio."), "Network error: the connection dropped midway.");
        assert_eq!(en("Falha de rede: a conexao falhou (host unreachable)."), "Network error: the connection failed (host unreachable).");
        assert_eq!(en("Lista incompleta ou guardada antes. Muitos pedidos ao GameBanana. Aguarde 3 s."), "Incomplete or cached list. Too many requests to GameBanana. Wait 3 s.");
        assert_eq!(en("Download incompleto: 10 de 2000 bytes."), "Incomplete download: 10 of 2000 bytes.");
        // Um nome igual a uma palavra da tabela é um nome.
        assert_eq!(en("Voce entrou na sala de Todos."), "You joined the room of Todos.");
        assert_eq!(en("Sua copia de Sala {} criada. e diferente da usada na sala."), "Your copy of Sala {} criada. is different from the one used in the room.");
        // Quase um molde não é o molde, e nada entra em pânico.
        for odd in ["", "Falha de rede: .", "Falha de rede: x", "Sala  criada", "Download incompleto: 10 bytes.", "çãé {} {t}"] {
            assert_eq!(en(odd), odd);
        }
        assert_eq!(phrase("Falha de rede: x."), "Falha de rede: x.", "em português, o texto do código");
    }
}
