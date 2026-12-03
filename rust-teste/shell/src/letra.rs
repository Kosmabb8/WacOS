//! letra.rs: synced & word-synced lyrics for the Dynamic Island and menu bar.
//! Priority: 1) local cache (%APPDATA%\Shell\letras\*.slrc) & user `letra_pasta` .lrc;
//! 2) LyricsPlus v2 (Apple Music / Musixmatch syllable-synced);
//! 3) LRCLIB (word-level `lyricsfile` -> line-synced `syncedLyrics`);
//! 4) NetEase Cloud Music fallback; 5) LRCLIB plainLyrics fallback.
//! Notifies the Dynamic Island (ilha::letra_mudou) whenever loading starts or finishes.
use std::sync::{Condvar, Mutex};

use comum::windows::core::PCWSTR;
use comum::windows::Win32::Globalization::{MultiByteToWideChar, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
use comum::windows::Win32::Networking::WinHttp::*;
use comum::{pc, wz};

use crate::{ilha, log, shell};

#[derive(Clone, Debug)]
pub struct Palavra {
    pub t0: f64,
    pub t1: f64,
    pub s: String,
}

#[derive(Clone, Debug)]
pub struct Linha {
    pub t: f64,
    pub t_fim: f64,
    pub s: String,
    pub palavras: Vec<Palavra>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EstadoLetra {
    #[default]
    Ocioso,
    Carregando,
    Pronto,
    SemLetra,
    Instrumental,
}

#[derive(Clone, Default)]
pub struct DadosLetra {
    pub gen: u64,
    pub estado: EstadoLetra,
    pub word_synced: bool,
    pub linhas: Vec<Linha>,
    pub dur: f64,
}

#[derive(Default)]
struct Estado {
    acordar: bool,
    parar: bool,
    rodando: bool,
    gen: u64,
    estado: EstadoLetra,
    word_synced: bool,
    ped_t: String,
    ped_a: String,
    ped_dur: f64,
    carga_t: String,
    carga_a: String,
    linhas: Vec<Linha>,
    dur: f64,
}

static MX: Mutex<Option<Estado>> = Mutex::new(None);
static CV: Condvar = Condvar::new();

fn pasta() -> String {
    std::env::var("APPDATA").map(|a| format!("{a}\\Shell")).unwrap_or_default()
}
fn minus(s: &str) -> String {
    s.to_lowercase()
}
fn contem(onde: &str, o: &str) -> bool {
    !o.is_empty() && minus(onde).contains(&minus(o))
}

/// Remove parentheticals/brackets and whitespace for fuzzy comparison
fn simples(s: &str) -> String {
    let mut o = String::new();
    let mut dentro = 0;
    for c in s.chars() {
        match c {
            '(' | '[' | '（' | '【' => dentro += 1,
            ')' | ']' | '）' | '】' => {
                if dentro > 0 {
                    dentro -= 1;
                }
            }
            ' ' | '\t' | '\'' | '’' | '"' | ',' | '.' | '!' | '?' | '-' | '–' | '—' => {}
            _ if dentro == 0 => {
                for lc in c.to_lowercase() {
                    o.push(lc);
                }
            }
            _ => {}
        }
    }
    o
}

/// Strip parentheticals/brackets and common Spotify remaster/edition suffixes ("Song (feat. X) - 2011 Remaster" -> "Song")
fn limpo_spotify(s: &str) -> String {
    let mut o = String::new();
    let mut nivel = 0;
    for c in s.chars() {
        match c {
            '(' | '（' | '[' | '【' => nivel += 1,
            ')' | '）' | ']' | '】' => {
                if nivel > 0 {
                    nivel -= 1;
                }
            }
            _ if nivel == 0 => o.push(c),
            _ => {}
        }
    }
    let mut res = o.trim().to_string();
    let low = res.to_lowercase();
    for sep in [" - ", " – ", " — "] {
        if let Some(idx) = low.find(sep) {
            let tail = &low[idx + sep.len()..];
            let is_edition = [
                "remaster", "live", "radio", "single", "edit", "deluxe", "explicit", "acoustic",
                "bonus", "from ", "version", "mix", "mono", "stereo", "soundtrack", "sped up",
                "slowed", "instrumental", "feat.", "ft.", "19", "20",
            ]
            .iter()
            .any(|k| tail.contains(k));
            if is_edition && idx > 0 {
                res.truncate(idx);
                break;
            }
        }
    }
    res.trim().to_string()
}

/// Split Spotify multi-artist strings ("The Weeknd, Daft Punk") into individual artists
fn artistas_lista(a: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in a.split([',', ';', '/', '&']) {
        let p = part.trim();
        if !p.is_empty() {
            out.push(p.to_string());
        }
    }
    if out.is_empty() && !a.trim().is_empty() {
        out.push(a.trim().to_string());
    }
    out
}

fn artista_principal(a: &str) -> String {
    artistas_lista(a).into_iter().next().unwrap_or_default()
}

/// Decode UTF-8 or fallback to GBK (code page 936) for legacy .lrc files
fn decodifica(b: &[u8]) -> String {
    let o = String::from_utf8_lossy(b).to_string();
    let ruins = o.chars().filter(|&c| c == '\u{FFFD}').count();
    if !o.is_empty() && ruins * 8 > o.chars().count() {
        unsafe {
            let n = MultiByteToWideChar(936, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None);
            if n > 0 {
                let mut w = vec![0u16; n as usize];
                MultiByteToWideChar(936, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut w));
                return String::from_utf16_lossy(&w);
            }
        }
    }
    o
}

fn ler_arquivo(p: &str) -> Option<String> {
    let mut b = std::fs::read(p).ok()?;
    if b.is_empty() || b.len() > 4 << 20 {
        return None;
    }
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        b.drain(..3);
    }
    let s = decodifica(&b);
    (!s.is_empty()).then_some(s)
}

fn hash_faixa(t: &str, a: &str) -> u64 {
    let k = format!("{}\u{1f}{}", simples(t), minus(a));
    let mut h: u64 = 1469598103934665603;
    for c in k.encode_utf16() {
        h ^= c as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

fn nome_cache_slrc(t: &str, a: &str) -> String {
    format!("{}\\letras\\{:016x}.slrc", pasta(), hash_faixa(t, a))
}

fn nome_cache_lrc(t: &str, a: &str) -> String {
    format!("{}\\letras\\{:016x}.lrc", pasta(), hash_faixa(t, a))
}

// ---- SLRC v2 cache format (lossless line + word/syllable timestamps)
fn serialize_slrc(linhas: &[Linha], dur: f64, word_synced: bool) -> String {
    let mut out = format!("#SLRC2\t{}\t{}\n", (dur * 1000.0).round() as i64, if word_synced { 1 } else { 0 });
    for ln in linhas {
        let t0 = (ln.t * 1000.0).round() as i64;
        let t1 = (ln.t_fim * 1000.0).round() as i64;
        let clean_s = ln.s.replace(['\t', '\r', '\n'], " ");
        out.push_str(&format!("L\t{t0}\t{t1}\t{clean_s}\n"));
        for w in &ln.palavras {
            let wt0 = (w.t0 * 1000.0).round() as i64;
            let wt1 = (w.t1 * 1000.0).round() as i64;
            let clean_w = w.s.replace(['\t', '\r', '\n'], " ");
            out.push_str(&format!("W\t{wt0}\t{wt1}\t{clean_w}\n"));
        }
    }
    out
}

fn parse_slrc(txt: &str) -> Option<(Vec<Linha>, f64, bool)> {
    let mut it = txt.lines();
    let hdr = it.next()?;
    if !hdr.starts_with("#SLRC2\t") {
        return None;
    }
    let parts: Vec<&str> = hdr.split('\t').collect();
    let dur = parts.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0) as f64 / 1000.0;
    let word_synced = parts.get(2).map(|&s| s == "1").unwrap_or(false);
    let mut linhas: Vec<Linha> = Vec::new();
    for line in it {
        let mut sp = line.splitn(4, '\t');
        let kind = sp.next().unwrap_or("");
        let t0 = sp.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0) as f64 / 1000.0;
        let t1 = sp.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0) as f64 / 1000.0;
        let s = sp.next().unwrap_or("").to_string();
        match kind {
            "L" => {
                if !s.trim().is_empty() {
                    linhas.push(Linha { t: t0, t_fim: t1.max(t0 + 0.1), s, palavras: Vec::new() });
                }
            }
            "W" => {
                if let Some(last) = linhas.last_mut() {
                    last.palavras.push(Palavra { t0, t1: t1.max(t0 + 0.05), s });
                }
            }
            _ => {}
        }
    }
    if linhas.is_empty() {
        return None;
    }
    let ws = word_synced && linhas.iter().any(|l| !l.palavras.is_empty());
    Some((linhas, dur, ws))
}

// ---- Standard LRC & Enhanced LRC (<mm:ss.xx>)
fn ler_tag(s: &str) -> Option<f64> {
    let (m, g) = s.split_once(':')?;
    if m.is_empty() || !s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ':') {
        return None;
    }
    Some(m.parse::<f64>().ok()? * 60.0 + g.parse::<f64>().unwrap_or(0.0))
}

fn parse_enhanced_words(corpo: &str, line_t: f64) -> (String, Vec<Palavra>) {
    if !corpo.contains('<') || !corpo.contains('>') {
        return (corpo.to_string(), Vec::new());
    }
    let mut words: Vec<(f64, String)> = Vec::new();
    let mut rest = corpo;
    let mut cur_t = line_t;
    while let Some(a) = rest.find('<') {
        let before = &rest[..a];
        if !before.is_empty() {
            words.push((cur_t, before.to_string()));
        }
        let after_a = &rest[a + 1..];
        let Some(b) = after_a.find('>') else {
            words.push((cur_t, rest[a..].to_string()));
            rest = "";
            break;
        };
        if let Some(t) = ler_tag(&after_a[..b]) {
            cur_t = t;
            rest = &after_a[b + 1..];
        } else {
            words.push((cur_t, rest[..a + 1 + b + 1].to_string()));
            rest = &after_a[b + 1..];
        }
    }
    if !rest.is_empty() {
        words.push((cur_t, rest.to_string()));
    }
    if words.len() < 2 {
        return (corpo.to_string(), Vec::new());
    }
    let full: String = words.iter().map(|(_, s)| s.as_str()).collect::<String>().trim().to_string();
    let mut out = Vec::with_capacity(words.len());
    for i in 0..words.len() {
        let t0 = words[i].0;
        let t1 = words.get(i + 1).map(|w| w.0).filter(|&nt| nt > t0 + 0.04).unwrap_or(t0 + 0.5);
        out.push(Palavra { t0, t1, s: words[i].1.clone() });
    }
    (full, out)
}

fn finalize_lines(mut out: Vec<Linha>, dur_hint: f64) -> Vec<Linha> {
    out.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
    // Fill missing t_fim from next line's start (including empty separator lines as end markers!)
    let mut clean: Vec<Linha> = Vec::with_capacity(out.len());
    for i in 0..out.len() {
        if out[i].s.trim().is_empty() {
            // An empty timestamped line marks the end of the previous line!
            if let Some(prev) = clean.last_mut() {
                if prev.t_fim <= prev.t + 0.05 && out[i].t > prev.t + 0.1 {
                    prev.t_fim = out[i].t;
                }
            }
            continue;
        }
        let mut ln = out[i].clone();
        if ln.t_fim <= ln.t + 0.05 {
            let next_t = out.get(i + 1).map(|n| n.t);
            ln.t_fim = match next_t {
                Some(nt) if nt > ln.t + 0.1 => (nt - 0.08).max(ln.t + 0.4).min(ln.t + 7.5),
                _ => {
                    if dur_hint > ln.t + 0.5 {
                        dur_hint.min(ln.t + 6.0)
                    } else {
                        ln.t + 4.5
                    }
                }
            };
        }
        // Fill missing last word t1 without stretching an already-known end timestamp
        if let Some(last_w) = ln.palavras.last_mut() {
            if last_w.t1 <= last_w.t0 + 0.05 && ln.t_fim > last_w.t0 + 0.05 {
                last_w.t1 = ln.t_fim;
            }
        }
        clean.push(ln);
    }
    clean
}

fn parse_lrc(txt: &str, dur_hint: f64) -> (Vec<Linha>, bool) {
    let mut raw = Vec::new();
    let mut any_words = false;
    for ln in txt.split('\n') {
        let ln = ln.trim_end_matches(['\r', '\t']);
        let mut ts = Vec::new();
        let mut rest = ln;
        let mut meta = false;
        while rest.starts_with('[') {
            let Some(e) = rest.find(']') else { break };
            match ler_tag(&rest[1..e]) {
                Some(t) => ts.push(t),
                None => {
                    meta = true;
                    break;
                }
            }
            rest = &rest[e + 1..];
        }
        if meta || ts.is_empty() {
            continue;
        }
        let corpo = rest.trim_matches([' ', '\t']);
        let (full, palavras) = parse_enhanced_words(corpo, ts[0]);
        if !palavras.is_empty() {
            any_words = true;
        }
        for t in ts {
            let pw = if palavras.is_empty() {
                Vec::new()
            } else {
                let dt = t - raw.last().map(|_: &Linha| 0.0).unwrap_or(0.0);
                let _ = dt;
                palavras.clone()
            };
            raw.push(Linha { t, t_fim: 0.0, s: full.clone(), palavras: pw });
        }
    }
    let clean = finalize_lines(raw, dur_hint);
    let ws = any_words && clean.iter().any(|l| !l.palavras.is_empty());
    (clean, ws)
}

// ---- LRCLIB `lyricsfile` YAML parser (word-level sync!)
fn unquote_yaml(raw: &str) -> String {
    let s = raw.trim_end_matches('\r');
    let trimmed = s.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let mut p = 0;
        let b = trimmed.as_bytes();
        if let Some(u) = pega_str(b, &mut p) {
            return u;
        }
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    trimmed.to_string()
}

fn parse_lyricsfile(yaml: &str, dur_hint: f64) -> Option<(Vec<Linha>, bool)> {
    let mut linhas: Vec<Linha> = Vec::new();
    let mut in_lines = false;
    let mut in_words = false;
    let mut cur_line: Option<Linha> = None;
    let mut cur_word_text: Option<String> = None;
    let mut cur_word_start: Option<f64> = None;
    let mut cur_word_end: Option<f64> = None;

    let flush_word = |cl: &mut Option<Linha>, wt: &mut Option<String>, ws: &mut Option<f64>, we: &mut Option<f64>| {
        if let (Some(l), Some(text), Some(t0)) = (cl.as_mut(), wt.take(), ws.take()) {
            let t1 = we.take().unwrap_or(0.0);
            if !text.is_empty() {
                l.palavras.push(Palavra { t0, t1, s: text });
            }
        } else {
            *wt = None;
            *ws = None;
            *we = None;
        }
    };

    let flush_line = |out: &mut Vec<Linha>, cl: &mut Option<Linha>| {
        if let Some(mut l) = cl.take() {
            // Compute missing per-word end times without stretching a short word across a long pause
            let n = l.palavras.len();
            for i in 0..n {
                if l.palavras[i].t1 <= l.palavras[i].t0 + 0.02 {
                    let chars = l.palavras[i].s.trim().chars().count() as f64;
                    let max_dur = (0.24 + chars * 0.075).clamp(0.32, 0.95);
                    let next_t = l.palavras.get(i + 1).map(|w| w.t0);
                    l.palavras[i].t1 = match next_t {
                        Some(nt) if nt > l.palavras[i].t0 + 0.03 => nt.min(l.palavras[i].t0 + max_dur),
                        _ if l.t_fim > l.palavras[i].t0 + 0.03 => l.t_fim.min(l.palavras[i].t0 + max_dur.max(0.65)),
                        _ => l.palavras[i].t0 + 0.45,
                    };
                }
            }
            // LRCLIB lyricsfile sometimes snaps word 0 to an early line timestamp long before word 1 starts
            if n >= 2 {
                let gap0 = l.palavras[1].t0 - l.palavras[0].t0;
                let w0_chars = l.palavras[0].s.trim().chars().count();
                let w1_span = (l.palavras[1].t1 - l.palavras[1].t0).max(0.05);
                if gap0 > 0.70 && w0_chars <= 6 && w1_span < gap0 * 0.40 {
                    let est = (0.18 + w0_chars as f64 * 0.055).clamp(0.24, 0.45);
                    let new_t0 = (l.palavras[1].t0 - est).max(l.palavras[0].t0);
                    l.palavras[0].t0 = new_t0;
                    l.palavras[0].t1 = l.palavras[1].t0;
                }
            }
            if !l.s.trim().is_empty() {
                out.push(l);
            }
        }
    };

    for raw_line in yaml.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        if indent == 0 && trimmed == "lines:" {
            in_lines = true;
            in_words = false;
            continue;
        }
        if !in_lines {
            continue;
        }
        // New top-level YAML key ends `lines:`
        if indent == 0 && !trimmed.starts_with('-') && trimmed.ends_with(':') {
            break;
        }
        // New line item: `- text: ...` or `- start_ms: ...` at indent <= 2 (not inside words)
        if indent <= 2 && trimmed.starts_with("- ") && (!in_words || indent == 0) {
            flush_word(&mut cur_line, &mut cur_word_text, &mut cur_word_start, &mut cur_word_end);
            flush_line(&mut linhas, &mut cur_line);
            in_words = false;
            let mut l = Linha { t: 0.0, t_fim: 0.0, s: String::new(), palavras: Vec::new() };
            let rest = trimmed[2..].trim_start();
            if let Some(v) = rest.strip_prefix("text:") {
                l.s = unquote_yaml(v);
            } else if let Some(v) = rest.strip_prefix("start_ms:") {
                l.t = v.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            } else if let Some(v) = rest.strip_prefix("end_ms:") {
                l.t_fim = v.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            }
            cur_line = Some(l);
            continue;
        }
        if in_words && trimmed.starts_with("- ") {
            flush_word(&mut cur_line, &mut cur_word_text, &mut cur_word_start, &mut cur_word_end);
            let rest = trimmed[2..].trim_start();
            if let Some(v) = rest.strip_prefix("text:") {
                cur_word_text = Some(unquote_yaml(v));
            } else if let Some(v) = rest.strip_prefix("start_ms:") {
                cur_word_start = v.trim().parse::<f64>().ok().map(|ms| ms / 1000.0);
            } else if let Some(v) = rest.strip_prefix("end_ms:") {
                cur_word_end = v.trim().parse::<f64>().ok().map(|ms| ms / 1000.0);
            }
            continue;
        }
        if in_words && indent >= 4 {
            if let Some(v) = trimmed.strip_prefix("text:") {
                cur_word_text = Some(unquote_yaml(v));
            } else if let Some(v) = trimmed.strip_prefix("start_ms:") {
                cur_word_start = v.trim().parse::<f64>().ok().map(|ms| ms / 1000.0);
            } else if let Some(v) = trimmed.strip_prefix("end_ms:") {
                cur_word_end = v.trim().parse::<f64>().ok().map(|ms| ms / 1000.0);
            }
            continue;
        }
        // Line-level properties
        if let Some(l) = cur_line.as_mut() {
            if trimmed == "words:" {
                in_words = true;
            } else if let Some(v) = trimmed.strip_prefix("text:") {
                in_words = false;
                l.s = unquote_yaml(v);
            } else if let Some(v) = trimmed.strip_prefix("start_ms:") {
                in_words = false;
                l.t = v.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            } else if let Some(v) = trimmed.strip_prefix("end_ms:") {
                in_words = false;
                l.t_fim = v.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            }
        }
    }
    flush_word(&mut cur_line, &mut cur_word_text, &mut cur_word_start, &mut cur_word_end);
    flush_line(&mut linhas, &mut cur_line);
    if linhas.is_empty() {
        return None;
    }
    let clean = finalize_lines(linhas, dur_hint);
    let ws = clean.iter().any(|l| !l.palavras.is_empty());
    Some((clean, ws))
}

fn plain_to_lines(plain: &str, dur: f64) -> Option<Vec<Linha>> {
    let raw: Vec<String> = plain
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !(l.starts_with('[') && l.ends_with(']')))
        .collect();
    if raw.len() < 2 {
        return None;
    }
    let total = if dur > 10.0 { dur } else { (raw.len() as f64 * 3.5).max(60.0) };
    let start = (total * 0.05).min(12.0);
    let end = (total * 0.94).max(start + 10.0);
    let step = (end - start) / raw.len() as f64;
    let out = raw
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let t = start + i as f64 * step;
            Linha { t, t_fim: t + step * 0.95, s, palavras: Vec::new() }
        })
        .collect();
    Some(out)
}

// ---- Minimal string-aware JSON scanner (zero external dependencies)
fn pula_esp(s: &[u8], p: &mut usize) {
    while *p < s.len() && matches!(s[*p], b' ' | b'\t' | b'\n' | b'\r') {
        *p += 1;
    }
}

fn pega_str(s: &[u8], p: &mut usize) -> Option<String> {
    pula_esp(s, p);
    if *p >= s.len() || s[*p] != b'"' {
        return None;
    }
    *p += 1;
    let mut b: Vec<u8> = Vec::new();
    let mut par: u32 = 0;
    while *p < s.len() {
        let c = s[*p];
        *p += 1;
        if c == b'"' {
            return Some(String::from_utf8_lossy(&b).to_string());
        }
        if c != b'\\' {
            b.push(c);
            continue;
        }
        if *p >= s.len() {
            break;
        }
        let e = s[*p];
        *p += 1;
        let mut add = |cp: u32| {
            if let Some(ch) = char::from_u32(cp) {
                let mut tmp = [0u8; 4];
                b.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
            }
        };
        match e {
            b'n' => b.push(b'\n'),
            b't' => b.push(b'\t'),
            b'r' => b.push(b'\r'),
            b'u' if *p + 4 <= s.len() => {
                let v = u32::from_str_radix(std::str::from_utf8(&s[*p..*p + 4]).unwrap_or("0"), 16).unwrap_or(0);
                *p += 4;
                if (0xD800..=0xDBFF).contains(&v) {
                    par = v;
                    continue;
                }
                if (0xDC00..=0xDFFF).contains(&v) && par != 0 {
                    add(0x10000 + ((par - 0xD800) << 10) + (v - 0xDC00));
                    par = 0;
                    continue;
                }
                add(v);
                par = 0;
            }
            _ => b.push(e),
        }
    }
    None
}

/// Find key at depth 1 inside a JSON object (properly skipping string literals)
fn chave_top(s: &[u8], nome: &str) -> Option<usize> {
    let n = nome.as_bytes();
    let mut d = 0i32;
    let mut em_str = false;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if em_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                em_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            if d == 1 && s[i..].starts_with(n) {
                let mut p = i + n.len();
                pula_esp(s, &mut p);
                if p < s.len() && s[p] == b':' {
                    return Some(p + 1);
                }
            }
            em_str = true;
            i += 1;
            continue;
        }
        if c == b'{' || c == b'[' {
            d += 1;
        } else if c == b'}' || c == b']' {
            d -= 1;
        }
        i += 1;
    }
    None
}

fn chave(s: &[u8], from: usize, nome: &str) -> Option<usize> {
    let n = nome.as_bytes();
    let mut i = from.min(s.len());
    let mut em_str = false;
    while i < s.len() {
        let c = s[i];
        if em_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                em_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            if s[i..].starts_with(n) {
                let mut p = i + n.len();
                pula_esp(s, &mut p);
                if p < s.len() && s[p] == b':' {
                    return Some(p + 1);
                }
            }
            em_str = true;
        }
        i += 1;
    }
    None
}

fn num_em(s: &[u8], mut p: usize) -> i64 {
    pula_esp(s, &mut p);
    let fim = s[p..].iter().position(|c| !(c.is_ascii_digit() || *c == b'-')).map(|x| x + p).unwrap_or(s.len());
    std::str::from_utf8(&s[p..fim]).ok().and_then(|x| x.parse().ok()).unwrap_or(0)
}

fn f64_em(s: &[u8], mut p: usize) -> f64 {
    pula_esp(s, &mut p);
    let fim = s[p..].iter().position(|c| !(c.is_ascii_digit() || *c == b'-' || *c == b'.')).map(|x| x + p).unwrap_or(s.len());
    std::str::from_utf8(&s[p..fim]).ok().and_then(|x| x.parse().ok()).unwrap_or(0.0)
}

fn bool_em(s: &[u8], mut p: usize) -> bool {
    pula_esp(s, &mut p);
    s[p..].starts_with(b"true")
}

/// Extract top-level `{...}` objects from a JSON array (string-safe!)
fn split_json_objects(s: &[u8], max_items: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut em_str = false;
    while i < s.len() && out.len() < max_items {
        let c = s[i];
        if em_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                em_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            em_str = true;
            i += 1;
            continue;
        }
        if c == b'{' {
            let start = i;
            let mut d = 0i32;
            let mut in_s = false;
            while i < s.len() {
                let b = s[i];
                if in_s {
                    if b == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b == b'"' {
                        in_s = false;
                    }
                    i += 1;
                    continue;
                }
                if b == b'"' {
                    in_s = true;
                } else if b == b'{' {
                    d += 1;
                } else if b == b'}' {
                    d -= 1;
                    if d == 0 {
                        out.push(&s[start..=i]);
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    out
}

fn url_enc(s: &str) -> String {
    let mut o = String::new();
    for c in s.bytes() {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
            o.push(c as char);
        } else {
            o.push_str(&format!("%{c:02X}"));
        }
    }
    o
}

fn http_req(host: &str, caminho: &str, headers: &str) -> Option<Vec<u8>> {
    unsafe {
        let ag = wz("WacOS/1.0");
        let ses = WinHttpOpen(pc(&ag), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if ses.is_null() {
            log!("letra: WinHttpOpen falhou");
            return None;
        }
        let _ = WinHttpSetTimeouts(ses, 3500, 3500, 5000, 8000);
        let h = wz(host);
        let con = WinHttpConnect(ses, pc(&h), INTERNET_DEFAULT_HTTPS_PORT, 0);
        let mut corpo = Vec::new();
        let mut ok = false;
        if !con.is_null() {
            let verb = wz("GET");
            let p = wz(caminho);
            let req = WinHttpOpenRequest(con, pc(&verb), pc(&p), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
            if !req.is_null() {
                let hdr: Vec<u16> = headers.encode_utf16().collect();
                if WinHttpSendRequest(req, Some(&hdr), None, 0, 0, 0).is_ok() && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok() {
                    let (mut st, mut n) = (0u32, 4u32);
                    let _ = WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut st as *mut u32 as *mut _), &mut n, std::ptr::null_mut());
                    if st == 200 {
                        let mut avail = 0u32;
                        while WinHttpQueryDataAvailable(req, &mut avail).is_ok() && avail > 0 && corpo.len() < 4 << 20 {
                            let mut chunk = vec![0u8; avail as usize];
                            let mut got = 0u32;
                            if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut got).is_err() || got == 0 {
                                break;
                            }
                            corpo.extend_from_slice(&chunk[..got as usize]);
                        }
                        ok = !corpo.is_empty();
                    }
                }
                let _ = WinHttpCloseHandle(req);
            }
            let _ = WinHttpCloseHandle(con);
        }
        let _ = WinHttpCloseHandle(ses);
        ok.then_some(corpo)
    }
}

/// Extract the `[...]` slice for a depth-1 JSON array key (string-safe)
fn json_array_slice<'a>(s: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut p = chave_top(s, key)?;
    pula_esp(s, &mut p);
    if p >= s.len() || s[p] != b'[' {
        return None;
    }
    let start = p;
    let mut d = 0i32;
    let mut in_s = false;
    while p < s.len() {
        let b = s[p];
        if in_s {
            if b == b'\\' {
                p += 2;
                continue;
            }
            if b == b'"' {
                in_s = false;
            }
            p += 1;
            continue;
        }
        if b == b'"' {
            in_s = true;
        } else if b == b'[' {
            d += 1;
        } else if b == b']' {
            d -= 1;
            if d == 0 {
                return Some(&s[start..=p]);
            }
        }
        p += 1;
    }
    None
}

// ---- LyricsPlus v2 (KPOE) provider: Apple Music / Musixmatch syllable-level sync (no auth required)
fn parse_lyricsplus(js: &[u8], dur_pedido: f64) -> Option<BuscaRes> {
    let kind = chave_top(js, "\"type\"").and_then(|mut q| pega_str(js, &mut q)).unwrap_or_default();
    let arr = json_array_slice(js, "\"lyrics\"")?;
    let objs = split_json_objects(arr, 400);
    if objs.is_empty() {
        return None;
    }
    let mut raw: Vec<Linha> = Vec::with_capacity(objs.len());
    let mut any_words = false;
    for (idx, obj) in objs.iter().enumerate() {
        let Some(qt) = chave_top(obj, "\"time\"") else { continue };
        let t0 = num_em(obj, qt) as f64 / 1000.0;
        let dur_ms = chave_top(obj, "\"duration\"").map(|q| num_em(obj, q)).unwrap_or(0);
        let t_fim = if dur_ms > 50 { t0 + dur_ms as f64 / 1000.0 } else { 0.0 };
        let text = chave_top(obj, "\"text\"").and_then(|mut q| pega_str(obj, &mut q)).unwrap_or_default();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip QQ Music songwriter credit banner occasionally emitted as line 0 ("Author1/Author2/Author3")
        if idx == 0 && trimmed.matches('/').count() >= 2 && trimmed.len() > 24 {
            continue;
        }
        let mut palavras = Vec::new();
        if let Some(syl_arr) = json_array_slice(obj, "\"syllabus\"") {
            for sobj in split_json_objects(syl_arr, 128) {
                let Some(st0) = chave_top(sobj, "\"time\"") else { continue };
                let wt0 = num_em(sobj, st0) as f64 / 1000.0;
                let wdur = chave_top(sobj, "\"duration\"").map(|q| num_em(sobj, q)).unwrap_or(0);
                let wt1 = if wdur > 30 { wt0 + wdur as f64 / 1000.0 } else { 0.0 };
                let ws = chave_top(sobj, "\"text\"").and_then(|mut q| pega_str(sobj, &mut q)).unwrap_or_default();
                if !ws.is_empty() {
                    palavras.push(Palavra { t0: wt0, t1: wt1, s: ws });
                }
            }
            // Fill any missing syllable end time from the next syllable
            let n = palavras.len();
            for i in 0..n {
                if palavras[i].t1 <= palavras[i].t0 + 0.02 {
                    let next_t = palavras.get(i + 1).map(|w| w.t0);
                    palavras[i].t1 = match next_t {
                        Some(nt) if nt > palavras[i].t0 + 0.03 => nt,
                        _ if t_fim > palavras[i].t0 + 0.03 => t_fim,
                        _ => palavras[i].t0 + 0.35,
                    };
                }
            }
        }
        if !palavras.is_empty() {
            any_words = true;
        }
        raw.push(Linha { t: t0, t_fim, s: trimmed.to_string(), palavras });
    }
    let clean = finalize_lines(raw, dur_pedido);
    if clean.is_empty() {
        return None;
    }
    let ws = any_words && kind.eq_ignore_ascii_case("word") && clean.iter().any(|l| !l.palavras.is_empty());
    let dur = if dur_pedido > 1.0 {
        dur_pedido
    } else {
        clean.last().map(|l| l.t_fim + 2.0).unwrap_or(0.0)
    };
    Some(BuscaRes::Linhas {
        linhas: clean,
        dur,
        word_synced: ws,
        fonte: if ws { "lyricsplus-word" } else { "lyricsplus-line" },
    })
}

fn lyricsplus(t: &str, a: &str, dur_pedido: f64) -> Option<BuscaRes> {
    if t.is_empty() || a.is_empty() {
        return None;
    }
    const HDR: &str = "User-Agent: WacOS/1.0 (https://github.com/renzyxx/WacOS)\r\nAccept: application/json\r\n";
    const HOSTS: [&str; 2] = ["lyricsplus.binimum.org", "lyricsplus.prjktla.my.id"];

    let t_clean = limpo_spotify(t);
    let a_main = artista_principal(a);
    let mut pairs: Vec<(&str, &str)> = vec![(t, a)];
    let tc = if t_clean.len() >= 2 { t_clean.as_str() } else { t };
    let am = if !a_main.is_empty() { a_main.as_str() } else { a };
    if tc != t || am != a {
        pairs.push((tc, am));
    }

    for host in HOSTS {
        for &(tq, aq) in &pairs {
            let mut path = format!(
                "/v2/lyrics/get?title={}&artist={}&source=apple,lyricsplus,musixmatch,spotify",
                url_enc(tq),
                url_enc(aq)
            );
            if dur_pedido > 1.0 {
                path.push_str(&format!("&duration={}", dur_pedido.round() as i64));
            }
            if let Some(js) = http_req(host, &path, HDR) {
                if let Some(res) = parse_lyricsplus(&js, dur_pedido) {
                    return Some(res);
                }
            }
        }
    }
    None
}

// ---- LRCLIB provider (primary, Spotify-friendly, word-synced + line-synced)
#[derive(Default)]
struct LrcItem {
    track: String,
    artist: String,
    dur: f64,
    instrumental: bool,
    has_word_sync: bool,
    lyricsfile: Option<String>,
    synced: Option<String>,
    plain: Option<String>,
}

fn parse_lrclib_item(obj: &[u8]) -> Option<LrcItem> {
    let mut x = LrcItem::default();
    if let Some(mut q) = chave_top(obj, "\"trackName\"") {
        x.track = pega_str(obj, &mut q).unwrap_or_default();
    }
    if x.track.is_empty() {
        if let Some(mut q) = chave_top(obj, "\"name\"") {
            x.track = pega_str(obj, &mut q).unwrap_or_default();
        }
    }
    if let Some(mut q) = chave_top(obj, "\"artistName\"") {
        x.artist = pega_str(obj, &mut q).unwrap_or_default();
    }
    if let Some(q) = chave_top(obj, "\"duration\"") {
        x.dur = f64_em(obj, q);
    }
    if let Some(q) = chave_top(obj, "\"instrumental\"") {
        x.instrumental = bool_em(obj, q);
    }
    if let Some(q) = chave_top(obj, "\"hasWordSync\"") {
        x.has_word_sync = bool_em(obj, q);
    }
    if let Some(mut q) = chave_top(obj, "\"lyricsfile\"") {
        x.lyricsfile = pega_str(obj, &mut q).filter(|s| !s.is_empty());
    }
    if let Some(mut q) = chave_top(obj, "\"syncedLyrics\"") {
        x.synced = pega_str(obj, &mut q).filter(|s| !s.is_empty());
    }
    if let Some(mut q) = chave_top(obj, "\"plainLyrics\"") {
        x.plain = pega_str(obj, &mut q).filter(|s| !s.is_empty());
    }
    (!x.track.is_empty()).then_some(x)
}

fn nota_lrclib(item: &LrcItem, t: &str, art: &str, dur_pedido: f64) -> i32 {
    if item.instrumental {
        return -1;
    }
    let (it, rt) = (simples(&item.track), simples(t));
    let (itc, rtc) = (simples(&limpo_spotify(&item.track)), simples(&limpo_spotify(t)));
    if it.is_empty() || rt.is_empty() {
        return -1;
    }
    let mut s = if it == rt {
        100
    } else if !itc.is_empty() && itc == rtc {
        90
    } else if it.contains(&rt) || rt.contains(&it) || (!itc.is_empty() && !rtc.is_empty() && (itc.contains(&rtc) || rtc.contains(&itc))) {
        45
    } else {
        return -1;
    };
    let req_arts = artistas_lista(art);
    let item_arts = artistas_lista(&item.artist);
    if !req_arts.is_empty() && !item_arts.is_empty() {
        let mut matched = false;
        for ra in &req_arts {
            let r_low = simples(ra);
            if r_low.is_empty() {
                continue;
            }
            for ia in &item_arts {
                let i_low = simples(ia);
                if !i_low.is_empty() && (i_low.contains(&r_low) || r_low.contains(&i_low)) {
                    matched = true;
                    break;
                }
            }
            if matched {
                break;
            }
        }
        if matched {
            s += 55;
        } else {
            return -1;
        }
    }
    if dur_pedido > 1.0 && item.dur > 1.0 {
        let dif = (dur_pedido - item.dur).abs();
        if dif <= 2.0 {
            s += 55;
        } else if dif <= 5.0 {
            s += 25;
        } else if dif <= 8.0 {
            s += 5;
        } else {
            return -1;
        }
    }
    if item.has_word_sync && item.lyricsfile.is_some() {
        s += 80;
    } else if item.synced.is_some() {
        s += 40;
    } else if item.plain.is_some() {
        s += 5;
    } else {
        return -1;
    }
    s
}

enum BuscaRes {
    Linhas { linhas: Vec<Linha>, dur: f64, word_synced: bool, fonte: &'static str },
    Instrumental,
}

fn item_to_res(item: &LrcItem, dur_pedido: f64) -> Option<BuscaRes> {
    if item.instrumental {
        return Some(BuscaRes::Instrumental);
    }
    let dur = if item.dur > 1.0 { item.dur } else { dur_pedido };
    if let Some(lf) = &item.lyricsfile {
        if let Some((ls, ws)) = parse_lyricsfile(lf, dur) {
            if !ls.is_empty() {
                let d = if dur > 1.0 { dur } else { ls.last().map(|l| l.t_fim + 2.0).unwrap_or(0.0) };
                return Some(BuscaRes::Linhas { linhas: ls, dur: d, word_synced: ws, fonte: if ws { "lrclib-word" } else { "lrclib-lf" } });
            }
        }
    }
    if let Some(sy) = &item.synced {
        let (ls, ws) = parse_lrc(sy, dur);
        if !ls.is_empty() {
            let d = if dur > 1.0 { dur } else { ls.last().map(|l| l.t_fim + 2.0).unwrap_or(0.0) };
            return Some(BuscaRes::Linhas { linhas: ls, dur: d, word_synced: ws, fonte: if ws { "lrclib-elrc" } else { "lrclib-sync" } });
        }
    }
    None
}

fn lrclib(t: &str, a: &str, dur_pedido: f64) -> (Option<BuscaRes>, Option<String>) {
    const HDR: &str = "User-Agent: WacOS/1.0 (https://github.com/renzyxx/WacOS)\r\nAccept: application/json\r\n";
    let mut best_synced: Option<BuscaRes> = None;
    let mut best_plain: Option<String> = None;
    let mut is_instrumental = false;

    // 1. Direct /api/get (fast exact match, returns word-sync when available)
    if !a.is_empty() {
        let mut path = format!("/api/get?track_name={}&artist_name={}", url_enc(t), url_enc(a));
        if dur_pedido > 1.0 {
            path.push_str(&format!("&duration={}", dur_pedido.round() as i64));
        }
        if let Some(js) = http_req("lrclib.net", &path, HDR) {
            if let Some(item) = parse_lrclib_item(&js) {
                if item.instrumental {
                    is_instrumental = true;
                } else {
                    if let Some(res) = item_to_res(&item, dur_pedido) {
                        if matches!(res, BuscaRes::Linhas { word_synced: true, .. }) {
                            return (Some(res), None);
                        }
                        best_synced = Some(res);
                    }
                    if best_plain.is_none() {
                        best_plain = item.plain;
                    }
                }
            }
        }
    }

    // 2. /api/search with cleaned title + primary artist (handles Spotify multi-artist & remasters, and upgrades line-sync to word-sync if present!)
    let t_clean = limpo_spotify(t);
    let t_q = if t_clean.len() >= 2 { t_clean.as_str() } else { t };
    let a_main = artista_principal(a);
    let mut queries: Vec<String> = Vec::new();
    if !a_main.is_empty() {
        queries.push(format!("/api/search?track_name={}&artist_name={}", url_enc(t_q), url_enc(&a_main)));
    }
    queries.push(format!("/api/search?q={}", url_enc(&if a_main.is_empty() { t_q.to_string() } else { format!("{t_q} {a_main}") })));

    for (qi, path) in queries.iter().enumerate() {
        // If we already got a good line-synced match from /api/get, only run the first targeted search to see if word-sync exists
        if qi > 0 && best_synced.is_some() {
            break;
        }
        let Some(js) = http_req("lrclib.net", path, HDR) else { continue };
        let objs = split_json_objects(&js, 20);
        let mut best_idx: Option<usize> = None;
        let mut best_score = -1;
        let items: Vec<LrcItem> = objs.iter().filter_map(|o| parse_lrclib_item(o)).collect();
        for (i, it) in items.iter().enumerate() {
            let sc = nota_lrclib(it, t, a, dur_pedido);
            if sc > best_score {
                best_score = sc;
                best_idx = Some(i);
            }
        }
        if let Some(idx) = best_idx {
            let item = &items[idx];
            if let Some(res) = item_to_res(item, dur_pedido) {
                let is_ws = matches!(res, BuscaRes::Linhas { word_synced: true, .. });
                if is_ws || best_synced.is_none() {
                    best_synced = Some(res);
                }
                if is_ws {
                    return (best_synced, None);
                }
            } else if best_plain.is_none() {
                best_plain = item.plain.clone();
            }
        } else if items.iter().any(|it| it.instrumental && simples(&it.track) == simples(t_q)) {
            is_instrumental = true;
        }
        if best_synced.is_some() {
            break;
        }
    }

    if best_synced.is_some() {
        return (best_synced, None);
    }
    if is_instrumental && best_plain.is_none() {
        return (Some(BuscaRes::Instrumental), None);
    }
    (None, best_plain)
}

// ---- NetEase Cloud Music fallback (for Asian tracks or tracks missing synced LRC on LRCLIB)
#[derive(Default, Clone)]
struct Achado {
    id: i64,
    dur: i64,
    nome: String,
    artista: String,
}

fn nota_netease(a: &Achado, t: &str, art: &str, dur_pedido: f64) -> i32 {
    let (an, at) = (simples(&a.nome), simples(t));
    if an.is_empty() || at.is_empty() {
        return -1;
    }
    let (ln, lt) = (simples(&limpo_spotify(&a.nome)), simples(&limpo_spotify(t)));
    let mut s = if an == at {
        100
    } else if !ln.is_empty() && ln == lt {
        85
    } else if an.contains(&at) || at.contains(&an) {
        40
    } else {
        return -1;
    };
    let req_arts = artistas_lista(art);
    let aa = simples(&a.artista);
    if !aa.is_empty() && !req_arts.is_empty() {
        if req_arts.iter().any(|r| {
            let rl = simples(r);
            !rl.is_empty() && (aa.contains(&rl) || rl.contains(&aa))
        }) {
            s += 50;
        } else {
            return -1;
        }
    }
    if dur_pedido > 1.0 && a.dur > 0 {
        let dif = (dur_pedido - a.dur as f64 / 1000.0).abs();
        if dif <= 3.0 {
            s += 25;
        } else if dif <= 8.0 {
            s += 8;
        } else {
            return -1;
        }
    }
    s
}

fn netease(t: &str, a: &str, dur_pedido: f64) -> Option<BuscaRes> {
    const HDR: &str = "User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64)\r\nReferer: https://music.163.com/\r\nAccept: application/json\r\n";
    let q = url_enc(&if a.is_empty() { t.to_string() } else { format!("{t} {}", artista_principal(a)) });
    let js = http_req("music.163.com", &format!("/api/search/get/web?s={q}&type=1&limit=10"), HDR)?;
    let p = js.windows(7).position(|w| w == b"\"songs\"")?;
    let objs = split_json_objects(&js[p..], 10);
    let mut cand: Vec<Achado> = Vec::new();
    for obj in objs {
        let mut x = Achado::default();
        if let Some(q) = chave_top(obj, "\"id\"") {
            x.id = num_em(obj, q);
        }
        if let Some(q) = chave_top(obj, "\"duration\"") {
            x.dur = num_em(obj, q);
        }
        if let Some(mut q) = chave_top(obj, "\"name\"") {
            x.nome = pega_str(obj, &mut q).unwrap_or_default();
        }
        if let Some(q) = chave(obj, 0, "\"artists\"") {
            if let Some(b) = obj[q..].iter().position(|&c| c == b'[').map(|x| x + q) {
                if let Some(mut n) = chave(obj, b, "\"name\"") {
                    x.artista = pega_str(obj, &mut n).unwrap_or_default();
                }
            }
        }
        if x.id > 0 && !x.nome.is_empty() {
            cand.push(x);
        }
    }
    let mut melhor: Option<usize> = None;
    let mut nt = -1;
    for (i, c) in cand.iter().enumerate() {
        let n = nota_netease(c, t, a, dur_pedido);
        if n > nt {
            nt = n;
            melhor = Some(i);
        }
    }
    let m = melhor.filter(|_| nt >= 0)?;
    let js = http_req("music.163.com", &format!("/api/song/lyric?id={}&lv=1&kv=0&tv=0", cand[m].id), HDR)?;
    let lrc = chave(&js, 0, "\"lyric\"").and_then(|mut q| pega_str(&js, &mut q)).unwrap_or_default();
    let dur = if cand[m].dur > 0 { cand[m].dur as f64 / 1000.0 } else { dur_pedido };
    let (ls, ws) = parse_lrc(&lrc, dur);
    if ls.is_empty() {
        return None;
    }
    let d = if dur > 1.0 { dur } else { ls.last().map(|l| l.t_fim + 2.0).unwrap_or(0.0) };
    Some(BuscaRes::Linhas { linhas: ls, dur: d, word_synced: ws, fonte: "netease" })
}

fn tem_letra_lrc(txt: &str) -> bool {
    !parse_lrc(txt, 0.0).0.is_empty()
}

/// Local .lrc files from user's `letra_pasta` or cache directory
fn local(t: &str, a: &str) -> Option<String> {
    let chave_ = simples(t);
    let art = minus(&artista_principal(a));
    if chave_.chars().count() < 2 {
        return None;
    }
    let mut pastas: Vec<String> = shell::setting("letra_pasta", "")
        .split(';')
        .map(|d| d.trim_matches([' ', '"', '\r']).to_string())
        .filter(|d| !d.is_empty())
        .collect();
    pastas.push(format!("{}\\letras", pasta()));
    for d in pastas {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let (mut forte, mut fraco) = (None, None);
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !n.to_lowercase().ends_with(".lrc") || e.path().is_dir() || !contem(&simples(&n), &chave_) {
                continue;
            }
            let Some(txt) = ler_arquivo(&format!("{d}\\{n}")) else { continue };
            if !tem_letra_lrc(&txt) {
                continue;
            }
            if !art.is_empty() && contem(&n, &art) {
                forte = Some(txt);
                break;
            }
            if fraco.is_none() {
                fraco = Some(txt);
            }
        }
        if forte.is_some() {
            return forte;
        }
        if fraco.is_some() {
            return fraco;
        }
    }
    None
}

fn buscar(t: &str, a: &str, dur_pedido: f64) -> Option<BuscaRes> {
    // 1. Cached SLRC (preserves word-sync!)
    let cache_slrc = nome_cache_slrc(t, a);
    if let Some(txt) = ler_arquivo(&cache_slrc) {
        if let Some((ls, d, ws)) = parse_slrc(&txt) {
            return Some(BuscaRes::Linhas { linhas: ls, dur: d, word_synced: ws, fonte: if ws { "cache-word" } else { "cache" } });
        }
    }
    // 2. Legacy cached LRC
    let cache_lrc = nome_cache_lrc(t, a);
    if let Some(txt) = ler_arquivo(&cache_lrc) {
        let (ls, ws) = parse_lrc(&txt, dur_pedido);
        if !ls.is_empty() {
            let d = if dur_pedido > 1.0 { dur_pedido } else { ls.last().map(|l| l.t_fim + 2.0).unwrap_or(0.0) };
            return Some(BuscaRes::Linhas { linhas: ls, dur: d, word_synced: ws, fonte: "cache-lrc" });
        }
    }
    let _ = std::fs::create_dir_all(format!("{}\\letras", pasta()));
    // 3. User's custom local .lrc folder
    if let Some(txt) = local(t, a) {
        let (ls, ws) = parse_lrc(&txt, dur_pedido);
        if !ls.is_empty() {
            let d = if dur_pedido > 1.0 { dur_pedido } else { ls.last().map(|l| l.t_fim + 2.0).unwrap_or(0.0) };
            let _ = std::fs::write(&cache_slrc, serialize_slrc(&ls, d, ws).as_bytes());
            return Some(BuscaRes::Linhas { linhas: ls, dur: d, word_synced: ws, fonte: "local" });
        }
    }
    // 4. LyricsPlus v2 (Apple Music / Musixmatch syllable-synced, exact start+end per word)
    let mut best_line: Option<BuscaRes> = None;
    if let Some(res) = lyricsplus(t, a, dur_pedido) {
        if let BuscaRes::Linhas { ref linhas, dur, word_synced, .. } = res {
            if word_synced {
                let _ = std::fs::write(&cache_slrc, serialize_slrc(linhas, dur, true).as_bytes());
                return Some(res);
            }
            best_line = Some(res);
        }
    }
    // 5. LRCLIB (word-synced lyricsfile upgrades line-sync; syncedLyrics fills gaps)
    let (lrc_res, plain_fallback) = lrclib(t, a, dur_pedido);
    if let Some(res) = lrc_res {
        let is_ws = matches!(res, BuscaRes::Linhas { word_synced: true, .. });
        if is_ws || best_line.is_none() {
            if let BuscaRes::Linhas { ref linhas, dur, word_synced, .. } = res {
                let _ = std::fs::write(&cache_slrc, serialize_slrc(linhas, dur, word_synced).as_bytes());
            }
            return Some(res);
        }
    }
    if let Some(res) = best_line {
        if let BuscaRes::Linhas { ref linhas, dur, word_synced, .. } = res {
            let _ = std::fs::write(&cache_slrc, serialize_slrc(linhas, dur, word_synced).as_bytes());
        }
        return Some(res);
    }
    // 6. NetEase fallback (synced LRC for tracks missing above)
    if let Some(res) = netease(t, a, dur_pedido) {
        if let BuscaRes::Linhas { ref linhas, dur, word_synced, .. } = res {
            let _ = std::fs::write(&cache_slrc, serialize_slrc(linhas, dur, word_synced).as_bytes());
        }
        return Some(res);
    }
    // 6. Plain lyrics fallback from LRCLIB (paced evenly across duration when no synced source exists)
    if let Some(plain) = plain_fallback {
        if let Some(ls) = plain_to_lines(&plain, dur_pedido) {
            let d = if dur_pedido > 1.0 { dur_pedido } else { ls.last().map(|l| l.t_fim + 2.0).unwrap_or(0.0) };
            return Some(BuscaRes::Linhas { linhas: ls, dur: d, word_synced: false, fonte: "lrclib-plain" });
        }
    }
    None
}

fn thread() {
    loop {
        let (t, a, dur_pedido) = {
            let mut g = MX.lock().unwrap();
            loop {
                let e = g.get_or_insert_with(Estado::default);
                if e.parar {
                    return;
                }
                if e.acordar {
                    break;
                }
                g = CV.wait(g).unwrap();
            }
            let e = g.as_mut().unwrap();
            e.acordar = false;
            if e.ped_t == e.carga_t && e.ped_a == e.carga_a {
                continue;
            }
            e.estado = EstadoLetra::Carregando;
            e.gen = e.gen.wrapping_add(1);
            (e.ped_t.clone(), e.ped_a.clone(), e.ped_dur)
        };
        ilha::letra_mudou();
        let r = if t.is_empty() { None } else { buscar(&t, &a, dur_pedido) };
        let mut msg = String::new();
        {
            let mut g = MX.lock().unwrap();
            let e = g.get_or_insert_with(Estado::default);
            if e.ped_t == t && e.ped_a == a {
                match r {
                    Some(BuscaRes::Linhas { linhas, dur, word_synced, fonte }) => {
                        let n = linhas.len();
                        let nw: usize = linhas.iter().map(|l| l.palavras.len()).sum();
                        msg = format!("letra: {t} -> {n} linha(s) [{fonte}{}]", if word_synced { format!(", {nw} palavras") } else { String::new() });
                        e.linhas = linhas;
                        e.dur = dur;
                        e.word_synced = word_synced;
                        e.estado = EstadoLetra::Pronto;
                    }
                    Some(BuscaRes::Instrumental) => {
                        msg = format!("letra: {t} instrumental");
                        e.linhas.clear();
                        e.dur = 0.0;
                        e.word_synced = false;
                        e.estado = EstadoLetra::Instrumental;
                    }
                    None => {
                        msg = format!("letra: {t} sem letra");
                        e.linhas.clear();
                        e.dur = 0.0;
                        e.word_synced = false;
                        e.estado = EstadoLetra::SemLetra;
                    }
                }
                e.carga_t = t.clone();
                e.carga_a = a.clone();
                e.gen = e.gen.wrapping_add(1);
            }
        }
        if !msg.is_empty() {
            log!("{msg}");
        }
        ilha::letra_mudou();
    }
}

/// Request lyrics for a track (callable from any thread); dur = track duration in seconds (0 = unknown)
pub fn pedir(t: &str, a: &str, dur: f64) {
    if t.is_empty() && a.is_empty() {
        return;
    }
    let mut g = MX.lock().unwrap();
    let e = g.get_or_insert_with(Estado::default);
    e.ped_dur = dur;
    if t == e.carga_t && a == e.carga_a && e.estado != EstadoLetra::SemLetra {
        e.ped_t = t.into();
        e.ped_a = a.into();
        return;
    }
    if t != e.ped_t || a != e.ped_a || e.estado == EstadoLetra::SemLetra {
        e.ped_t = t.into();
        e.ped_a = a.into();
        e.linhas.clear();
        e.dur = 0.0;
        e.word_synced = false;
        e.estado = EstadoLetra::Carregando;
        e.carga_t.clear();
        e.carga_a.clear();
        e.acordar = true;
        e.gen = e.gen.wrapping_add(1);
        if !e.rodando {
            e.rodando = true;
            std::thread::spawn(thread);
        }
    }
    CV.notify_one();
}

pub fn estado() -> EstadoLetra {
    MX.lock().unwrap().as_ref().map(|e| e.estado).unwrap_or(EstadoLetra::Ocioso)
}

/// Whether the current track has lyrics loaded
pub fn tem() -> bool {
    MX.lock().unwrap().as_ref().map(|e| e.linhas.iter().any(|x| !x.s.is_empty())).unwrap_or(false)
}

/// Track duration known from lyrics (fallback for players that omit timeline duration)
pub fn duracao() -> f64 {
    MX.lock().unwrap().as_ref().map(|e| e.linhas.last().map(|l| e.dur.max(l.t_fim + 1.0)).unwrap_or(e.dur)).unwrap_or(0.0)
}

/// Returns a cloned snapshot only when the generation counter changed (zero alloc per frame!)
pub fn snapshot_se_mudou(ultimo_gen: u64) -> Option<DadosLetra> {
    let g = MX.lock().unwrap();
    let e = g.as_ref()?;
    if e.gen == ultimo_gen {
        return None;
    }
    Some(DadosLetra {
        gen: e.gen,
        estado: e.estado,
        word_synced: e.word_synced,
        linhas: e.linhas.clone(),
        dur: e.dur,
    })
}

/// Active lyric line text at `pos` (used by menu bar)
pub fn texto(pos: f64) -> String {
    let g = MX.lock().unwrap();
    let Some(e) = g.as_ref() else { return String::new() };
    if e.linhas.is_empty() {
        return String::new();
    }
    let at = e.linhas.partition_point(|l| l.t <= pos + 0.08);
    if at > 0 && !e.linhas[at - 1].s.is_empty() {
        return e.linhas[at - 1].s.clone();
    }
    e.linhas[at..].iter().find(|l| !l.s.is_empty()).map(|l| l.s.clone()).unwrap_or_default()
}

#[allow(dead_code)]
pub fn parar() {
    let mut g = MX.lock().unwrap();
    g.get_or_insert_with(Estado::default).parar = true;
    CV.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_lyricsfile_and_slrc_roundtrip() {
        let yaml = r#"version: '1.0'
metadata:
  title: Blinding Lights
  artist: The Weeknd
  duration_ms: 200000
lines:
- text: I've been tryna call
  start_ms: 27100
  end_ms: 28198
  words:
  - text: 'I''ve '
    start_ms: 27139
  - text: 'been '
    start_ms: 27528
  - text: 'tryna '
    start_ms: 27819
  - text: call
    start_ms: 28130
- text: Second line
  start_ms: 30000
  end_ms: 32000
  words:
  - text: 'Second '
    start_ms: 30000
  - text: line
    start_ms: 31000
"#;
        let (lines, ws) = parse_lyricsfile(yaml, 200.0).expect("should parse lyricsfile");
        assert!(ws);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].s, "I've been tryna call");
        assert_eq!(lines[0].palavras.len(), 4);
        assert_eq!(lines[0].palavras[0].s, "I've ");
        assert!((lines[0].palavras[0].t0 - 27.139).abs() < 0.001);
        assert!((lines[0].palavras[0].t1 - 27.528).abs() < 0.001);

        // Roundtrip through SLRC cache format
        let slrc = serialize_slrc(&lines, 200.0, ws);
        let (lines2, dur2, ws2) = parse_slrc(&slrc).expect("should parse slrc");
        assert!(ws2);
        assert!((dur2 - 200.0).abs() < 0.01);
        assert_eq!(lines2.len(), 2);
        assert_eq!(lines2[0].palavras[0].s, "I've ");
    }

    #[test]
    fn test_spotify_normalization_and_json_split() {
        assert_eq!(limpo_spotify("Bohemian Rhapsody - Remastered 2011"), "Bohemian Rhapsody");
        assert_eq!(limpo_spotify("FE!N (feat. Playboi Carti)"), "FE!N");
        assert_eq!(artista_principal("The Weeknd, Daft Punk"), "The Weeknd");

        let json = br#"[{"trackName":"A {brace} song","artistName":"Art","hasWordSync":true},{"trackName":"B","artistName":"Art"}]"#;
        let objs = split_json_objects(json, 10);
        assert_eq!(objs.len(), 2);
        let it0 = parse_lrclib_item(objs[0]).unwrap();
        assert_eq!(it0.track, "A {brace} song");
        assert!(it0.has_word_sync);
    }

    #[test]
    fn test_parse_lyricsplus_and_first_word_clamp() {
        let js = br#"{"type":"Word","lyrics":[{"time":8567,"duration":2660,"text":"Boy now who smokes","syllabus":[{"time":8567,"duration":546,"text":"Boy "},{"time":9113,"duration":768,"text":"now "},{"time":9881,"duration":549,"text":"who "},{"time":10430,"duration":797,"text":"smokes"}]}]}"#;
        let Some(BuscaRes::Linhas { linhas, word_synced, fonte, .. }) = parse_lyricsplus(js, 198.0) else {
            panic!("should parse lyricsplus");
        };
        assert!(word_synced);
        assert_eq!(fonte, "lyricsplus-word");
        assert_eq!(linhas.len(), 1);
        assert_eq!(linhas[0].palavras.len(), 4);
        assert!((linhas[0].palavras[0].t0 - 8.567).abs() < 0.001);
        assert!((linhas[0].palavras[0].t1 - 9.113).abs() < 0.001);

        let yaml = "lines:\n- text: I'ma fuck up\n  start_ms: 318\n  end_ms: 1600\n  words:\n  - text: 'I''ma '\n    start_ms: 318\n  - text: 'fuck '\n    start_ms: 1481\n  - text: up\n    start_ms: 1529\n";
        let (lines, ws) = parse_lyricsfile(yaml, 87.0).expect("should parse");
        assert!(ws);
        let w0_dur = lines[0].palavras[0].t1 - lines[0].palavras[0].t0;
        assert!(w0_dur < 0.50, "first word should not linger across 1.16s gap, got {w0_dur}");
    }
}
