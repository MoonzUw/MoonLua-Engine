//! O idioma escolhido em Opções vale nas outras telas: HUD, menu de mods com a pergunta de apagar, e Select. Um teste só: o idioma
//! é do processo.

use moonlua_engine::audio::MenuAudio;
use moonlua_engine::gfx::{FontId, RenderCmd, RenderList, TextMetrics};
use moonlua_engine::medals_menu::{MedalArt, MedalsScreen};
use moonlua_engine::menu::{MenuContext, MenuInput};
use moonlua_engine::mod_download::DlError;
use moonlua_engine::mods::ModManager;
use moonlua_engine::mods_menu::ModsState;
use moonlua_engine::online_menu::OnlineState;
use moonlua_engine::options::OptionsState;
use moonlua_engine::settings::{tr, Language, SaveData, Settings};

struct Mono;
impl TextMetrics for Mono {
    fn measure(&self, _: FontId, size: f32, s: &str) -> f32 {
        s.chars().count() as f32 * size * 0.5
    }
}

fn texts(draw: impl FnOnce(&mut RenderList)) -> Vec<String> {
    let mut out = RenderList::with_capacity(64, 256);
    draw(&mut out);
    out.cmds().iter().filter_map(|c| if let RenderCmd::Text { start, len, .. } = c { Some(out.text_of(*start, *len).to_owned()) } else { None }).collect()
}

#[test]
fn the_language_reaches_every_screen() {
    let root = std::env::temp_dir().join(format!("moonlua-language-{}", std::process::id()));
    std::fs::create_dir_all(root.join("mods/A/images")).expect("pasta");
    std::fs::write(root.join("mods/A/pack.json"), r#"{"name":"Alfa"}"#).expect("pack");
    // SAFETY: único teste deste binário; nenhuma outra thread lê o ambiente agora.
    unsafe { std::env::set_var("MOONLUA_CONFIG_DIR", root.join("cfg")) };
    let mut ctx = MenuContext::new(MenuAudio::silent());

    let question = |ctx: &mut MenuContext| {
        let mut s = ModsState::detached(ModManager::discover(&root));
        s.on_enter(ctx);
        s.update(&MenuInput { remove: true, ..Default::default() }, 0.016, ctx);
        texts(|out| s.render(ctx, out, &Mono))
    };
    let has = |list: &[String], what: &str| assert!(list.iter().any(|t| t == what), "falta `{what}` em {list:?}");
    let pt = question(&mut ctx);
    ["Apagar este mod do disco?", "Nao", "Baixar mods (Tab)"].iter().for_each(|w| has(&pt, w));
    assert_eq!((moonz_select::lang::tr("a", "b"), tr("a", "b")), ("a", "a"));

    // Trocado na tela de Opções: vale na hora, sem reabrir nada.
    let mut settings = Settings { language: Language::English, ..Settings::default() };
    OptionsState::default().update(&MenuInput::default(), 0.016, &mut ctx, &mut settings);
    assert_eq!((Language::current(), tr("a", "b"), moonz_select::lang::tr("a", "b")), (Language::English, "b", "b"));
    let en = question(&mut ctx);
    ["Delete this mod from disk?", "No", "Get mods (Tab)"].iter().for_each(|w| has(&en, w));
    assert!(!en.iter().any(|t| t.contains("Apagar")), "{en:?}");
    // O modo online inteiro: menu, abas, lista de amigos, rodapé e ajuda.
    let online = |ctx: &mut MenuContext| {
        let (mut s, mut set, save) = (OnlineState::new(), Settings { language: Language::current(), ..Settings::default() }, SaveData::default());
        let mut all = Vec::new();
        for keys in [MenuInput { down: true, ..Default::default() }, MenuInput { up: true, ..Default::default() }, MenuInput { right: true, ..Default::default() }, MenuInput { tab: true, ..Default::default() }] {
            s.update(&keys, 0.016, ctx, &mut set, &save);
            all.extend(texts(|out| s.render(ctx, out, &Mono)));
        }
        all
    };
    let words = ["CREATE MATCH", "FIND MATCHES", "Type", "Difficulty", "CREATE ROOM", "FRIENDS (0)", "REQUESTS (0)", "Nobody here yet", "< Guest >", "Join by code", "Up/Down: row | Left/Right: change | Enter: confirm | Tab: friends | Esc: back"];
    let en = online(&mut ctx);
    words.iter().for_each(|w| has(&en, w));
    // Nada em português sobra na tela.
    for t in &en {
        let left = ["Enter: digitar", "Sala", "Musica", "Semana", "Modo", "partida", "Convidado", "servidor", "Ninguem", "Voce", "Nenhuma", "Cima"].iter().find(|w| t.contains(*w));
        assert!(left.is_none(), "em português: {t}");
    }
    // Medalhas e Story Mode, a linha da conta em Opções, e as mecânicas.
    let medals = MedalsScreen::open();
    let art = MedalArt::default();
    let en = texts(|out| medals.render(&ctx, &art, out, &Mono));
    ["No medals to show", "Arrows: choose | Tab: refresh | Esc: back"].iter().for_each(|w| has(&en, w));
    for t in &en {
        assert!(!["Setas", "Newgrounds desligado", " de ", "medalha"].iter().any(|w| t.contains(w)), "em português: {t}");
    }
    assert_eq!(moonlua_engine::modifiers::Mechanics::Off.label(), "OFF");
    assert_eq!(moonlua_engine::mod_engine::ModEngine::Unknown.label(), "Unknown");
    for (pt, en) in [
        ("Conectado como @moonz", "Connected as @moonz"),
        ("Login falhou: Falha de rede: a conexao falhou (x).", "Sign-in failed: Network error: the connection failed (x)."),
        ("A medalha 7 nao foi aceita: resposta inesperada; desisti depois de 5 tentativas", "Medal 7 was not accepted: unexpected answer; gave up after 5 tries"),
    ] {
        assert_eq!(moonlua_engine::i18n::phrase(pt), en);
    }
    Language::Portuguese.apply();
    let pt = online(&mut ctx);
    ["CRIAR PARTIDA", "BUSCAR PARTIDAS", "AMIGOS (0)", "< Convidado >", "Ninguem por aqui ainda"].iter().for_each(|w| has(&pt, w));
    Language::English.apply();
    // O motivo de um erro de download também.
    let e = DlError::NeedsBrowser("o arquivo nao esta mais la").to_string();
    assert_eq!(moonlua_engine::i18n::phrase(&e), "Direct download unavailable: the file is no longer there.");

    // Sem tradução, o português.
    assert_eq!((moonlua_engine::i18n::t("texto sem entrada"), tr("só pt", "")), ("texto sem entrada", "só pt"));

    // Gravado, volta com o jogo; um idioma que não existe cai no padrão.
    settings.language = Language::Portuguese;
    settings.save();
    Language::English.apply();
    assert_eq!((Settings::load().language, Language::current()), (Language::Portuguese, Language::Portuguese));
    std::fs::write(root.join("cfg/settings.json"), r#"{"screen_language":"xx"}"#).expect("grava");
    for bak in ["settings.json.bak", "settings.json.bak2"] {
        let _ = std::fs::remove_file(root.join("cfg").join(bak));
    }
    Settings::load();
    assert_eq!((Language::current(), tr("a", "b")), (Language::English, "b"));
    let _ = std::fs::remove_dir_all(&root);
}
