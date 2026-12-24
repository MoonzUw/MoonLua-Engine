//! Mensagens do lobby: um POST por pedido, com o JSON no campo de formulário `request`.
//!
//! Pedido: `{"v":1,"token":"...","op":"create",...}`. Resposta: `{"ok":true,"data":{...}}` ou
//! `{"ok":false,"error":{"code":"auth","message":"..."}}`. O `token` é do lobby (vem no `hello`) e não tem relação com a
//! sessão do Newgrounds. `examples/online_server.rs` é um servidor completo e serve de referência.
//!
//! **Versão.** Todo pedido leva `v` ([`VERSION`]) e a resposta do `hello` traz o `v` que o servidor vai falar com este
//! cliente (ausente = 1). Um servidor que não fala a versão pedida responde o erro `version`, com o `v` dele ao lado de
//! `code`. Os dois lados olham `v` antes do resto da mensagem, cujo formato pode ter mudado.
//!
//! Tudo que chega passa por [`Snapshot::cleaned`]/[`Room::cleaned`]: textos cortados e sem controles, listas limitadas,
//! e um item malformado não derruba os outros.

use crate::song::Difficulty;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

/// Suba quando uma mensagem mudar de forma que o outro lado, sem atualizar, não entenda. Campo novo e opcional não conta.
pub const VERSION: u32 = 1;
pub const CODE_LEN: usize = 6;
/// Sem `0/O`, `1/I/L`: o código é ditado e copiado à mão.
pub const CODE_CHARS: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
pub const MAX_NICK: usize = 24;
const MAX_TEXT: usize = 64;
const MAX_ROOMS: usize = 100;
const MAX_FRIENDS: usize = 200;
const MAX_INBOX: usize = 50;
const MAX_SLOTS: u8 = 8;

/// O que o jogador aceitou mostrar: só dados públicos, e só declarados. Quem prova a sessão é o `token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub nick: String,
    pub id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    #[default]
    Song,
    Week,
}

/// Música ou semana. `id` = nome da pasta da música, ou o arquivo da semana.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Target {
    pub kind: TargetKind,
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Os dois tocam o mesmo lado; vence a maior pontuação.
    #[default]
    Rival,
    /// Um toca o jogador e o outro, o oponente. Ainda não dá para jogar ([`RoomSpec::playable`]).
    Versus,
}

/// A partida que o jogador montou, antes de conferir os arquivos.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Draft {
    pub target: Target,
    pub difficulty: Difficulty,
    pub mode: Mode,
    pub public: bool,
}

/// [`Draft`] com o hash dos arquivos ([`super::verify`]): o que vai pela rede.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpec {
    pub target: Target,
    #[serde(with = "difficulty")]
    pub difficulty: Difficulty,
    pub mode: Mode,
    pub public: bool,
    pub hash: String,
}

/// O que ainda falta, dito igual no formulário, na sala e pelo servidor.
pub const NO_VERSUS: &str = "Versus em tempo real ainda nao esta implementado.";
pub const NO_WEEK: &str = "Partida com a semana inteira ainda nao esta implementada.";

/// `Err` = o motivo de a partida ainda não poder ser jogada.
pub fn playable(mode: Mode, kind: TargetKind) -> Result<(), &'static str> {
    match (mode, kind) {
        (Mode::Versus, _) => Err(NO_VERSUS),
        (_, TargetKind::Week) => Err(NO_WEEK),
        _ => Ok(()),
    }
}

impl RoomSpec {
    pub fn playable(&self) -> Result<(), &'static str> {
        playable(self.mode, self.target.kind)
    }
}

mod difficulty {
    use super::*;

    pub fn serialize<S: serde::Serializer>(d: &Difficulty, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(d.as_str())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Difficulty, D::Error> {
        let s = String::deserialize(d)?;
        Difficulty::parse(&s).ok_or_else(|| serde::de::Error::custom("dificuldade desconhecida"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    pub code: String,
    pub host: String,
    #[serde(flatten)]
    pub spec: RoomSpec,
    pub players: Vec<String>,
    pub slots: u8,
    /// Quem está pronto, na ordem de `players`.
    #[serde(default)]
    pub ready: Vec<bool>,
    /// Há uma partida em andamento.
    #[serde(default)]
    pub playing: bool,
}

/// Como um jogador está na partida. Vai a cada segundo: só números.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub score: i64,
    pub combo: u32,
    /// Em %, com duas casas.
    pub accuracy: f64,
    pub misses: u32,
    /// Posição na música.
    pub ms: u32,
    /// A música acabou: estes números são finais.
    pub done: bool,
}

impl Progress {
    /// Valores que a tela sabe mostrar, e a mesma precisão nos dois lados da comparação.
    pub fn cleaned(mut self) -> Self {
        const MAX_SCORE: i64 = 999_999_999;
        self.score = self.score.clamp(-MAX_SCORE, MAX_SCORE);
        let a = if self.accuracy.is_finite() { self.accuracy.clamp(0.0, 100.0) } else { 0.0 };
        self.accuracy = (a * 100.0).round() / 100.0;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RivalStatus {
    /// Terminou a música.
    Done,
    /// Saiu antes do fim.
    Left,
    #[default]
    #[serde(other)]
    Playing,
}

/// O outro jogador, visto por mim. Resposta de [`Request::Report`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RivalState {
    pub status: RivalStatus,
    #[serde(default)]
    pub progress: Progress,
}

impl RivalState {
    pub fn cleaned(self) -> Self {
        Self { progress: self.progress.cleaned(), ..self }
    }
}

/// A partida da sala: a que vai começar, a que está em andamento ou a última.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameInfo {
    /// Muda a cada partida.
    pub id: u64,
    /// Quanto falta para começar, contado do envio da resposta. Negativo = já começou.
    pub starts_in_ms: i64,
    pub rival: String,
    pub state: RivalState,
}

impl Room {
    pub fn free(&self) -> usize {
        usize::from(self.slots).saturating_sub(self.players.len())
    }

    /// `None` = sala que a tela não saberia mostrar.
    pub fn cleaned(mut self) -> Option<Self> {
        self.code = parse_code(&self.code)?;
        if !(1..=MAX_SLOTS).contains(&self.slots) || self.spec.target.id.trim().is_empty() {
            return None;
        }
        clean(&mut self.host, MAX_NICK);
        clean(&mut self.spec.target.title, MAX_TEXT);
        if self.spec.target.title.is_empty() {
            self.spec.target.title.clone_from(&self.spec.target.id);
            clean(&mut self.spec.target.title, MAX_TEXT);
        }
        self.players.truncate(MAX_SLOTS.into());
        self.players.iter_mut().for_each(|p| clean(p, MAX_NICK));
        self.ready.resize(self.players.len(), false);
        Some(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    Online,
    /// Numa sala.
    Room,
    #[serde(other)]
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friend {
    pub id: u64,
    pub nick: String,
    pub status: Presence,
    /// Link da imagem; só vale nos domínios do Newgrounds.
    #[serde(default)]
    pub avatar: String,
}

/// Algo à espera de resposta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub id: u64,
    pub from: String,
    #[serde(flatten)]
    pub kind: PendingKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PendingKind {
    Friend,
    Invite { code: String },
    Challenge { spec: RoomSpec, score: i64 },
}

/// O estado do lobby para este jogador.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    #[serde(deserialize_with = "each")]
    pub rooms: Vec<Room>,
    #[serde(deserialize_with = "each")]
    pub friends: Vec<Friend>,
    #[serde(deserialize_with = "each")]
    pub inbox: Vec<Pending>,
    /// A sala em que estou.
    pub room: Option<Room>,
    /// Meu lugar em `room.players`.
    pub seat: Option<usize>,
    pub game: Option<GameInfo>,
}

/// Um item malformado (ou de uma versão mais nova) fica de fora, sem perder a lista.
fn each<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    let all = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(all.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

impl Snapshot {
    pub fn cleaned(self) -> Self {
        let mut friends = self.friends;
        friends.truncate(MAX_FRIENDS);
        friends.iter_mut().for_each(|f| clean(&mut f.nick, MAX_NICK));
        let mut inbox = self.inbox;
        inbox.truncate(MAX_INBOX);
        for p in &mut inbox {
            clean(&mut p.from, MAX_NICK);
            if let PendingKind::Challenge { spec, .. } = &mut p.kind {
                clean(&mut spec.target.title, MAX_TEXT);
            }
        }
        Self {
            rooms: self.rooms.into_iter().filter_map(Room::cleaned).take(MAX_ROOMS).collect(),
            friends,
            inbox,
            room: self.room.and_then(Room::cleaned),
            seat: self.seat,
            game: self.game.map(|mut g| {
                clean(&mut g.rival, MAX_NICK);
                g.starts_in_ms = g.starts_in_ms.clamp(-3_600_000, 60_000);
                g.state = g.state.cleaned();
                g
            }),
        }
    }
}

fn first_version() -> u32 {
    1
}

/// Resposta do `hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    /// Versão do protocolo desta sessão. Os primeiros servidores não mandavam: ausente = 1.
    #[serde(default = "first_version")]
    pub v: u32,
    pub token: String,
    pub nick: String,
    /// O servidor aceitou a [`Identity`]; `false` = convidado.
    #[serde(default)]
    pub newgrounds: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Com o `token` de uma sessão ainda viva no envelope, continua nela. Um nick ou id em uso por outra sessão não é
    /// entregue: a resposta vem com `newgrounds: false`.
    Hello { identity: Option<Identity> },
    /// Devolve o [`Snapshot`] e conta como sinal de vida.
    Sync,
    Create { room: RoomSpec },
    /// Dados da sala, para conferir os arquivos antes de entrar.
    Lookup { code: String },
    Join { code: String, hash: String },
    Leave,
    Invite { friend: u64 },
    Challenge { friend: u64, spec: RoomSpec, score: i64 },
    AddFriend { nick: String },
    Answer { id: u64, accept: bool },
    /// Com todos prontos o servidor marca o começo ([`GameInfo::starts_in_ms`]).
    Ready { on: bool },
    /// Meu estado na partida. Devolve o [`RivalState`].
    Report { game: u64, progress: Progress },
}

#[derive(Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    pub token: Option<String>,
    #[serde(flatten)]
    pub request: Request,
}

/// Tira controles e corta em `max` letras.
pub fn clean(s: &mut String, max: usize) {
    if s.chars().any(char::is_control) || s.chars().nth(max).is_some() || s.trim().len() != s.len() {
        *s = s.trim().chars().filter(|c| !c.is_control()).take(max).collect();
    }
}

/// Código digitado: aceita minúsculas, espaços e hífen. `None` = não é um código.
pub fn parse_code(text: &str) -> Option<String> {
    let code: String = text.chars().filter(|c| !matches!(c, ' ' | '-')).map(|c| c.to_ascii_uppercase()).collect();
    (code.len() == CODE_LEN && code.chars().all(|c| CODE_CHARS.contains(c))).then_some(code)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn room(code: &str, players: &[&str]) -> Room {
        Room {
            code: code.into(),
            host: players.first().map_or("", |p| p).to_string(),
            spec: RoomSpec {
                target: Target { kind: TargetKind::Song, id: "bopeebo".into(), title: "Bopeebo".into() },
                difficulty: Difficulty::Hard,
                mode: Mode::Versus,
                public: true,
                hash: "abc".into(),
            },
            players: players.iter().map(|p| p.to_string()).collect(),
            slots: 2,
            ready: vec![false; players.len()],
            playing: false,
        }
    }

    #[test]
    fn room_roundtrips_in_the_documented_shape() {
        let r = room("ABC234", &["moonz"]);
        let v = serde_json::to_value(&r).expect("json");
        assert_eq!(
            v,
            json!({"code":"ABC234","host":"moonz","target":{"kind":"song","id":"bopeebo","title":"Bopeebo"},
                   "difficulty":"hard","mode":"versus","public":true,"hash":"abc","players":["moonz"],"slots":2,"ready":[false],"playing":false})
        );
        assert_eq!(serde_json::from_value::<Room>(v).expect("sala"), r);
        assert_eq!((r.free(), room("ABC234", &["a", "b"]).free()), (1, 0));
    }

    #[test]
    fn requests_and_inbox_roundtrip() {
        let spec = room("ABC234", &["a"]).spec;
        for request in [
            Request::Hello { identity: None },
            Request::Sync,
            Request::Create { room: spec.clone() },
            Request::Join { code: "ABC234".into(), hash: "h".into() },
            Request::Challenge { friend: 7, spec: spec.clone(), score: 123 },
            Request::Answer { id: 1, accept: false },
            Request::Ready { on: true },
            Request::Report { game: 9, progress: Progress { score: -5, combo: 3, accuracy: 97.25, misses: 1, ms: 1500, done: true } },
        ] {
            let text = serde_json::to_string(&Envelope { v: VERSION, token: Some("t".into()), request: request.clone() }).expect("json");
            let back: Envelope = serde_json::from_str(&text).expect("pedido");
            assert_eq!((back.request, back.token.as_deref()), (request, Some("t")));
        }
        for kind in [PendingKind::Friend, PendingKind::Invite { code: "ABC234".into() }, PendingKind::Challenge { spec, score: 9 }] {
            let p = Pending { id: 3, from: "x".into(), kind };
            assert_eq!(serde_json::from_value::<Pending>(serde_json::to_value(&p).expect("json")).expect("item"), p);
        }
    }

    #[test]
    fn bad_items_are_dropped_and_texts_are_cleaned() {
        let good = serde_json::to_value(room("abc-234", &["mo\u{1b}onz"])).expect("json");
        let mut weird = good.clone();
        weird["difficulty"] = json!("impossivel");
        let mut full = good.clone();
        full["slots"] = json!(200);
        let v = json!({
            "rooms": [good, weird, full, 7, {"code":"X"}],
            "friends": [{"id":1,"nick":"a".repeat(99),"status":"dormindo"}, {"id":"x"}],
            "inbox": [{"id":1,"from":"b","kind":"presente"}, {"id":2,"from":"b","kind":"friend"}],
            "novo": true
        });
        let s = serde_json::from_value::<Snapshot>(v).expect("lista").cleaned();
        assert_eq!((s.rooms.len(), s.rooms[0].code.as_str(), s.rooms[0].host.as_str()), (1, "ABC234", "moonz"));
        assert_eq!((s.friends.len(), s.friends[0].nick.len(), s.friends[0].status), (1, MAX_NICK, Presence::Offline));
        assert_eq!((s.inbox.len(), &s.inbox[0].kind, s.room), (1, &PendingKind::Friend, None));
    }

    #[test]
    fn game_and_progress_have_the_documented_shape() {
        let p = Progress { score: 1200, combo: 7, accuracy: 98.5, misses: 1, ms: 30_500, done: false };
        assert_eq!(serde_json::to_value(p).expect("json"), json!({"score":1200,"combo":7,"accuracy":98.5,"misses":1,"ms":30500,"done":false}));
        let v = json!({"seat":1,"game":{"id":4,"starts_in_ms":9_999_999,"rival":"a\u{7}na","state":{"status":"playing","progress":{"score":5}}}});
        let g = serde_json::from_value::<Snapshot>(v).expect("estado").cleaned().game.expect("partida");
        assert_eq!((g.starts_in_ms, g.rival.as_str(), g.state.progress.score, g.state.progress.accuracy), (60_000, "ana", 5, 0.0));
        // Números absurdos e um estado de uma versão mais nova não passam para a tela.
        let s: RivalState = serde_json::from_value(json!({"status":"dancando","progress":{"score":i64::MAX,"accuracy":812.123}})).expect("rival");
        let s = s.cleaned();
        assert_eq!((s.status, s.progress.score, s.progress.accuracy), (RivalStatus::Playing, 999_999_999, 100.0));
        assert_eq!(Progress { accuracy: 97.123_456, ..p }.cleaned().accuracy, 97.12);
        // Sala de um servidor antigo, sem `ready`.
        let mut old = serde_json::to_value(room("ABC234", &["a", "b"])).expect("json");
        old.as_object_mut().expect("objeto").retain(|k, _| k != "ready" && k != "playing");
        let r = serde_json::from_value::<Room>(old).expect("sala").cleaned().expect("sala");
        assert_eq!((r.ready, r.playing), (vec![false, false], false));
    }

    #[test]
    fn only_a_rival_song_can_be_played() {
        assert_eq!(playable(Mode::Rival, TargetKind::Song), Ok(()));
        assert_eq!(playable(Mode::Rival, TargetKind::Week), Err(NO_WEEK));
        assert_eq!(playable(Mode::Versus, TargetKind::Song), Err(NO_VERSUS));
        assert_eq!(playable(Mode::Versus, TargetKind::Week), Err(NO_VERSUS));
    }

    #[test]
    fn codes_are_normalized() {
        assert_eq!(parse_code(" abc-234 ").as_deref(), Some("ABC234"));
        for bad in ["", "ABC23", "ABC2345", "ABC23O", "ABC23!", "ÁBC234"] {
            assert_eq!(parse_code(bad), None, "{bad}");
        }
    }
}
