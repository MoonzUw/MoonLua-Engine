//! Configuração por variáveis de ambiente. Um valor inválido impede o servidor de abrir, em vez de virar outro em silêncio.

use super::lobby::Limits;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub bind: SocketAddr,
    pub limits: Limits,
    /// Pedidos por segundo de cada IP. 0 = sem limite.
    pub ip_rate: f64,
    /// Só destes endereços o `X-Forwarded-For` é aceito.
    pub trusted: Vec<IpAddr>,
}

impl Default for Config {
    fn default() -> Self {
        Self { bind: SocketAddr::from(([127, 0, 0, 1], 8787)), limits: Limits::default(), ip_rate: 20.0, trusted: Vec::new() }
    }
}

impl Config {
    /// `get` = [`std::env::var`], trocável nos testes. Vazio = padrão.
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        fn parse<T: std::str::FromStr>(name: &str, text: &str, hint: &str) -> Result<T, String> {
            text.parse().map_err(|_| format!("{name}={text}: {hint}"))
        }
        let var = |name: &str| get(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let secs = |name: &str, default: Duration, min: u64| match var(name) {
            None => Ok(default),
            Some(v) => match parse::<u64>(name, &v, "use segundos inteiros")? {
                n if (min..=30 * 24 * 3600).contains(&n) => Ok(Duration::from_secs(n)),
                _ => Err(format!("{name}={v}: use de {min} a {} segundos", 30 * 24 * 3600)),
            },
        };
        let count = |name: &str, default: usize| var(name).map_or(Ok(default), |v| parse(name, &v, "use um numero inteiro"));
        let rate = |name: &str, default: f64| match var(name) {
            None => Ok(default),
            // Menos de 1 por segundo barraria um jogador comum numa sala.
            Some(v) => match parse::<f64>(name, &v, "use um numero")? {
                n if n == 0.0 || (1.0..=1e6).contains(&n) => Ok(n),
                _ => Err(format!("{name}={v}: use 0 (sem limite) ou de 1 para cima")),
            },
        };
        let d = Self::default();
        Ok(Self {
            bind: var("ONLINE_BIND").map_or(Ok(d.bind), |v| parse("ONLINE_BIND", &v, "use ip:porta, como 127.0.0.1:8787"))?,
            limits: Limits {
                // No menu principal o jogo só fala a cada 30 s.
                session_ttl: secs("ONLINE_SESSION_TTL", d.limits.session_ttl, 45)?,
                room_ttl: secs("ONLINE_ROOM_TTL", d.limits.room_ttl, 60)?,
                session_rate: rate("ONLINE_RATE_SESSION", d.limits.session_rate)?,
                max_sessions: count("ONLINE_MAX_SESSIONS", d.limits.max_sessions)?.max(1),
                sessions_per_ip: count("ONLINE_SESSIONS_PER_IP", d.limits.sessions_per_ip)?,
            },
            ip_rate: rate("ONLINE_RATE_IP", d.ip_rate)?,
            trusted: var("ONLINE_TRUSTED_PROXIES")
                .iter()
                .flat_map(|v| v.split(','))
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| parse("ONLINE_TRUSTED_PROXIES", v, "use IPs separados por virgula").map(|ip: IpAddr| ip.to_canonical()))
                .collect::<Result<_, _>>()?,
        })
    }
}
