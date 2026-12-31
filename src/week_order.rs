//! Onde um mod quer a semana dele na lista do Story e do Freeplay. Sem pedido, vale [`crate::song::week_sort_key`].
//!
//! O pedido vem do mod, de um destes lugares (o primeiro vence):
//! - `"after": "<id>"` no JSON da semana (`data/levels/<id>.json`);
//! - `insertAfterWeek('<id>', ['<semana>', …])` num script do mod: a lista escrita ali, ou numa `var` do mesmo arquivo.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::hx_read::calls;
use crate::script_entry::{quoted, read_script};

/// A função que os mods copiam uns dos outros para pôr as semanas deles no meio da lista.
const MOVE: &str = "insertAfterWeek";

/// `(semana, vem depois de)`.
type Order = Vec<(String, String)>;

static READ: Mutex<Option<(u64, Arc<Order>)>> = Mutex::new(None);

/// Os textos de `['a', 'b']`.
fn list(text: &str) -> Vec<String> {
    let inner = text.trim().strip_prefix('[').and_then(|t| t.split(']').next()).unwrap_or_default();
    inner.split(',').filter_map(|p| quoted(p.trim()).map(|q| q.0.to_owned())).collect()
}

/// O que `var name = …` recebe em `script`.
fn value_of<'a>(script: &'a str, name: &str) -> Option<&'a str> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    script.match_indices("var ").find_map(|(at, _)| {
        let rest = script[at + 4..].trim_start().strip_prefix(name).filter(|r| !r.starts_with(word))?;
        let (kind, value) = rest.split_once('=')?;
        (!kind.contains([';', '\n'])).then_some(value)
    })
}

fn parse(script: &str) -> Order {
    let mut out = Order::new();
    for args in calls(script, MOVE) {
        let (Some(anchor), Some(weeks)) = (args.first().and_then(|a| quoted(a.trim())), args.get(1).map(|w| w.trim())) else { continue };
        let weeks = if weeks.starts_with('[') { args[1..].join(",") } else { value_of(script, weeks).unwrap_or_default().to_owned() };
        out.extend(list(&weeks).into_iter().map(|w| (w, anchor.0.to_owned())));
    }
    out
}

/// O que os scripts dos mods ativos pedem; lido uma vez por troca de mods.
fn asked() -> Arc<Order> {
    let now = crate::assets::mods_generation();
    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, order)) = read.as_ref().filter(|r| r.0 == now) {
        return order.clone();
    }
    let files: Vec<PathBuf> = crate::assets::mods().mod_roots().iter().flat_map(|r| crate::story_mix::hxc_under(r.join("scripts"))).collect();
    let order = Arc::new(files.iter().filter_map(|p| read_script(p)).filter(|t| t.contains(MOVE)).flat_map(|t| parse(&t)).collect::<Order>());
    *read = Some((now, order.clone()));
    order
}

/// Põe as semanas que pediram um lugar logo depois da que elas citam. `weeks` já está na ordem comum; uma que cita outra que não
/// existe fica onde estava.
pub fn arrange<T>(weeks: &mut Vec<T>, levels: &[(String, serde_json::Value)], id: impl Fn(&T) -> &str) {
    let own = levels.iter().filter_map(|(week, v)| Some((week.clone(), v.get("after")?.as_str()?.to_owned())));
    let mut order: Order = own.collect();
    order.extend(asked().iter().cloned());
    place(weeks, &order, id);
}

fn place<T>(weeks: &mut Vec<T>, order: &[(String, String)], id: impl Fn(&T) -> &str) {
    let mut done: Vec<&str> = Vec::new();
    for (week, anchor) in order {
        if week == anchor || done.contains(&week.as_str()) {
            continue;
        }
        let at = |weeks: &[T], name: &str| weeks.iter().position(|w| id(w) == name);
        let (Some(from), Some(_)) = (at(weeks, week), at(weeks, anchor)) else { continue };
        let moved = weeks.remove(from);
        // Várias depois da mesma ficam na ordem em que foram pedidas.
        let mut to = at(weeks, anchor).map_or(weeks.len(), |i| i + 1);
        while weeks.get(to).is_some_and(|w| order.iter().any(|(o, a)| a == anchor && done.contains(&o.as_str()) && o == id(w))) {
            to += 1;
        }
        weeks.insert(to, moved);
        done.push(week);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(all: &[(&str, &str)]) -> Order {
        all.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
    }

    fn placed(weeks: &[&str], order: &[(&str, &str)]) -> Vec<String> {
        let mut weeks: Vec<String> = weeks.iter().map(|w| (*w).to_owned()).collect();
        place(&mut weeks, &pairs(order), |w| w);
        weeks
    }

    #[test]
    fn reads_the_place_a_script_asks_for() {
        let by_name = "class M {\n var extras:Array<String> = ['um', \"dois\"];\n function a() { insertAfterWeek('week3', extras); }\n function insertAfterWeek(weekName:String, songs:Array<String>) {}\n}";
        assert_eq!(parse(by_name), pairs(&[("um", "week3"), ("dois", "week3")]));
        assert_eq!(parse("insertAfterWeek('week6', ['tres', 'quatro']);"), pairs(&[("tres", "week6"), ("quatro", "week6")]));
        assert_eq!(parse("insertAfterWeek(alvo, lista); insertAfterWeek('x', sumiu); insertAfterWeek('x'"), Order::new());
    }

    #[test]
    fn weeks_go_right_after_the_one_they_name() {
        let all = ["week5", "week6", "week7", "a", "b"];
        assert_eq!(placed(&all, &[("a", "week6"), ("b", "week6")]), ["week5", "week6", "a", "b", "week7"]);
        assert_eq!(placed(&all, &[("b", "week5"), ("b", "week7")]), ["week5", "b", "week6", "week7", "a"], "o primeiro pedido vence");
        assert_eq!(placed(&all, &[("a", "week9"), ("z", "week5"), ("b", "b")]), all, "sem a outra semana nada muda");
    }
}
