//! main.cpp (a parte que roda o Shell de verdade): o gancho do teclado (tecla Windows = Launchpad, Win+Espaço,
//! Alt+Tab, Win+Q/H/W, teclas de volume e mídia...), a barra de tarefas do Windows escondida enquanto o Shell roda,
//! a área de trabalho de cada monitor (barra em cima, Dock na borda dele), a janela de mensagens (ShellMensagens:
//! ajustes mudaram, reiniciar, painéis de fora, WM_COPYDATA dos apps), tela cheia, saída e queda (tudo devolvido).
//! O modo nativo (o Shell dentro do explorer.exe) não foi portado.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;

use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::System::DataExchange::COPYDATASTRUCT;
use comum::windows::Win32::System::Diagnostics::Debug::*;
use comum::windows::Win32::System::LibraryLoader::*;
use comum::windows::Win32::System::Ole::OleInitialize;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::System::SystemInformation::GetTickCount;
use comum::windows::Win32::System::Threading::*;
use comum::windows::Win32::UI::Accessibility::*;
use comum::windows::Win32::UI::HiDpi::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Input::{GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD};
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::sobre;
use crate::revelar;
use crate::ponteiro;
use crate::jogo;
use crate::seletor;
use crate::{abrir, alertas, atalhos, barras, bloqueio, missioncontrol, quicklook, widgets, atualizacao, boot, brilho, cantos, dashboard, dialogs, encaixe, espacos, genio, indice, instalados, janelas, palco, limites, menus, migrar, notarapida, pastas, progresso, siri, som, sombras, memoria, tempo};
use crate::{anim, apps, backdrop, central, dock, ilha, launchpad, leve, liquid, log, menubar, mesa, notificacoes, sentinela, shell, spotlight, tray, ui};

const KEY_MARK: usize = 0x5348_4C4C; // teclas que nós mesmos injetamos
const WM_APP_LAUNCHPAD: u32 = WM_APP + 30;
const WM_APP_SETTINGS: u32 = WM_APP + 31;
const WM_APP_MISSION: u32 = WM_APP + 32;
const WM_APP_SNAP: u32 = WM_APP + 33;
const WM_APP_SPOTLIGHT: u32 = WM_APP + 34;
const WM_APP_MONITOR: u32 = WM_APP + 35;
const WM_APP_SWITCH: u32 = WM_APP + 36;
const WM_APP_SWITCH_KEY: u32 = WM_APP + 37;
const WM_APP_SWITCH_END: u32 = WM_APP + 38;
const WM_APP_LOCK: u32 = WM_APP + 39;
const WM_APP_WINKEY: u32 = WM_APP + 40;
const WM_APP_CAPTURA: u32 = WM_APP + 41;
const WM_APP_VOLUME: u32 = WM_APP + 42;
const WM_APP_MACKEY: u32 = WM_APP + 43;
const WM_APP_EXPOSE: u32 = WM_APP + 44;
const WM_APP_SIRI: u32 = WM_APP + 45;
const MM_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced";

static MSG_WND: AtomicIsize = AtomicIsize::new(0);
static QUITTING: AtomicBool = AtomicBool::new(false);
static CRASHED: AtomicBool = AtomicBool::new(false);
static SESSION_ENDING: AtomicBool = AtomicBool::new(false);
static ORIG_WORK: Mutex<RECT> = Mutex::new(RECT { left: 0, top: 0, right: 0, bottom: 0 });
static HIDDEN_BARS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
static WM_SHELLHOOK: AtomicU32 = AtomicU32::new(0);
// estado do gancho do teclado (só a thread do gancho mexe)
static ALT_TAB: AtomicBool = AtomicBool::new(false);
static KB_HOOK: AtomicIsize = AtomicIsize::new(0);
static MAC_KEYS: AtomicBool = AtomicBool::new(true);
static WIN_H_VOZ: AtomicBool = AtomicBool::new(false);
/// issue #91: Ajustes > Teclado > "Alt+Tab: seletor de apps do Mac" (seletor_mac=0 deixa o Alt+Tab para o Windows)
static SELETOR_MAC: AtomicBool = AtomicBool::new(true);
static SPOT_ATALHO: AtomicI32 = AtomicI32::new(0);
static FULL_HOOK: AtomicBool = AtomicBool::new(true);
static VOLUME_KEYS: AtomicBool = AtomicBool::new(true);
static CAPTURA_EXE: AtomicBool = AtomicBool::new(false);
// PR #339: mapeamento do teclado ao estilo Mac (Alt e Ctrl esquerdos trocados, atalhos de Espaço)
static SWAP_LEFT_MODS: AtomicBool = AtomicBool::new(false);
static MAC_SPACE_KEYS: AtomicBool = AtomicBool::new(false);
static STOP_OTHER_MAPS: AtomicBool = AtomicBool::new(false);
static REMAP_BLOCKED: AtomicBool = AtomicBool::new(false);
static SWAPPED_ALT: AtomicBool = AtomicBool::new(false);
static SWAPPED_CTRL: AtomicBool = AtomicBool::new(false);
static REMAP_SPACE_HELD: AtomicBool = AtomicBool::new(false);
static KEY_THREAD_ON: AtomicBool = AtomicBool::new(false);
/// Alt+Tab do Mac mesmo com a tecla Windows deixada para o Windows (tecla_windows_launchpad=0); fora do modo só Dock
static ALT_TAB_SEMPRE: AtomicBool = AtomicBool::new(true);
/// Win+S: a Siri pronta (lido fora do gancho: shell::setting espera a releitura dos ajustes e a chave é um arquivo)
static SIRI_PRONTA: AtomicBool = AtomicBool::new(false);
/// último aviso que o gancho do teclado recebeu (GetTickCount): o vigia compara com o Raw Input
static GANCHO_VISTO: AtomicU32 = AtomicU32::new(0);
/// a tecla Windows física chega como F13 (Scancode Map ligado em Ajustes > Teclado)
static TECLA_F13: AtomicBool = AtomicBool::new(false);
fn update_keyboard_remap() {
    crate::teclas::recarregar(); // issue #568: os atalhos escolhidos em Ajustes > Teclado
    TECLA_F13.store(shell::setting("tecla_win_f13", "0") == "1", Ordering::Relaxed);
    SWAP_LEFT_MODS.store(shell::setting("trocar_alt_ctrl_esquerdos", "0") == "1", Ordering::Relaxed);
    MAC_SPACE_KEYS.store(shell::setting("atalhos_espaco_mac", "0") == "1", Ordering::Relaxed);
    let stop = shell::setting("parar_mapeamentos_externos", "0") == "1";
    STOP_OTHER_MAPS.store(stop, Ordering::Relaxed);
    if !stop {
        REMAP_BLOCKED.store(false, Ordering::Relaxed);
        return;
    }
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    unsafe {
        let mut minha = 0u32;
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut minha).is_err() {
            REMAP_BLOCKED.store(true, Ordering::Relaxed);
            return;
        }
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            REMAP_BLOCKED.store(true, Ordering::Relaxed);
            return;
        };
        let mut bloqueado = false;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = String::from_utf16_lossy(&e.szExeFile[..e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)]).to_lowercase();
                let kbm = n == "powertoys.keyboardmanagerengine.exe";
                if kbm || n.starts_with("autohotkey") {
                    let mut outra = 0u32;
                    if ProcessIdToSessionId(e.th32ProcessID, &mut outra).is_ok() && outra == minha {
                        bloqueado = true;
                        if kbm {
                            // o evento de saída do próprio módulo: os outros PowerToys continuam
                            use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
                            if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, w!("Local\\TerminateKBMSharedEvent-a787c967-55b6-47de-94d9-56f39fed839e")) {
                                let _ = SetEvent(ev);
                                let _ = CloseHandle(ev);
                            }
                        }
                    }
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        REMAP_BLOCKED.store(bloqueado, Ordering::Relaxed);
    }
}
/// true = a tecla foi trocada aqui (o gancho engole a original)
fn remap_mac_keyboard(k: &KBDLLHOOKSTRUCT, down: bool) -> bool {
    if (k.flags.0 & LLKHF_INJECTED.0) != 0 || k.dwExtraInfo == KEY_MARK {
        return false;
    }
    let active = !REMAP_BLOCKED.load(Ordering::Relaxed) && !bloqueio::active();
    if k.vkCode == VK_SPACE.0 as u32 {
        if REMAP_SPACE_HELD.load(Ordering::Relaxed) {
            if !down {
                REMAP_SPACE_HELD.store(false, Ordering::Relaxed);
            }
            return true;
        }
        if !down || !active || !MAC_SPACE_KEYS.load(Ordering::Relaxed) || down_now(VK_SHIFT) || down_now(VK_RMENU) || down_now(VK_RCONTROL) || down_now(VK_LWIN) || down_now(VK_RWIN) {
            return false;
        }
        let held_ctrl = down_now(VK_LCONTROL);
        let held_alt = down_now(VK_LMENU);
        let (sa, sc) = (SWAPPED_ALT.load(Ordering::Relaxed), SWAPPED_CTRL.load(Ordering::Relaxed));
        let physical_ctrl = sc || (held_ctrl && !sa);
        let physical_alt = sa || (held_alt && !sc);
        if physical_ctrl == physical_alt {
            return false;
        }
        REMAP_SPACE_HELD.store(true, Ordering::Relaxed);
        if physical_alt {
            if held_alt {
                inject(0xE8, false);
                inject(0xE8, true);
            }
            post(WM_APP_SPOTLIGHT, 0, 0);
        } else {
            let modk = if sc { VK_LMENU.0 as u32 } else { VK_LCONTROL.0 as u32 };
            inject(modk, true);
            inject(VK_LWIN.0 as u32, false);
            inject(VK_SPACE.0 as u32, false);
            inject(VK_SPACE.0 as u32, true);
            inject(VK_LWIN.0 as u32, true);
            inject(modk, false);
        }
        return true;
    }
    if k.vkCode != VK_LMENU.0 as u32 && k.vkCode != VK_LCONTROL.0 as u32 {
        return false;
    }
    let is_alt = k.vkCode == VK_LMENU.0 as u32;
    let swapped = if is_alt { &SWAPPED_ALT } else { &SWAPPED_CTRL };
    if !swapped.load(Ordering::Relaxed) && (!down || !active || !SWAP_LEFT_MODS.load(Ordering::Relaxed)) {
        return false;
    }
    inject(if is_alt { VK_LCONTROL.0 as u32 } else { VK_LMENU.0 as u32 }, !down);
    swapped.store(down, Ordering::Relaxed);
    true
}
fn ensure_key_thread(needed: bool) {
    if needed && !KEY_THREAD_ON.swap(true, Ordering::Relaxed) {
        std::thread::spawn(key_thread);
    }
}
#[derive(Default)]
struct Kb {
    win_down: bool,
    win_combo: bool,
    win_eaten: bool,
    space_held: bool,
    tab_held: bool,
    win_vk: u32,
    win_at: u32,
    win_passed: bool,
    spot_segura: bool,
    mac_key_vk: u32,
    cap_key: u32,
    /// o Win desceu com o Launchpad/Spotlight aberto: nem o descer nem o soltar foram para o Windows
    win_engolido: bool,
    /// pedido de 02/12/2026: o Win desceu e o Windows ainda não o viu (o Shell segura a tecla; só a repassa se vier uma
    /// combinação do Windows). Sem o Win descendo no Windows, não há Iniciar para abrir no soltar
    win_segurado: bool,
    /// o Win foi injetado manualmente para uma combinação do Windows (ex: Win+V, Win+.): injetar o soltar no fim
    win_injetado: bool,
}
static KB: Global<Option<Kb>> = Global::new(None);
fn kb() -> &'static mut Kb {
    KB.get().get_or_insert_with(Kb::default)
}
fn msg() -> HWND {
    HWND(MSG_WND.load(Ordering::Relaxed) as *mut _)
}
fn post(m: u32, w: usize, l: isize) {
    unsafe {
        let _ = PostMessageW(msg(), m, WPARAM(w), LPARAM(l));
    }
}
fn inject(vk: u32, up: bool) {
    let mut i = INPUT { r#type: INPUT_KEYBOARD, ..Default::default() };
    let ext = vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32;
    i.Anonymous.ki = KEYBDINPUT { wVk: VIRTUAL_KEY(vk as u16), dwFlags: KEYBD_EVENT_FLAGS((if up { KEYEVENTF_KEYUP.0 } else { 0 }) | if ext { KEYEVENTF_EXTENDEDKEY.0 } else { 0 }), dwExtraInfo: KEY_MARK, ..Default::default() };
    unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) };
}
fn down_now(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) < 0 }
}
fn le_atalho_spot() -> i32 {
    match shell::setting("atalho_spotlight", "win").as_str() {
        "alt" => 1,
        "ctrl" => 2,
        _ => 0,
    }
}
unsafe extern "system" fn key_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    GANCHO_VISTO.store(GetTickCount(), Ordering::Relaxed);
    let next = || CallNextHookEx(HHOOK(KB_HOOK.load(Ordering::Relaxed) as *mut _), code, w, l);
    if code != HC_ACTION as i32 {
        return next();
    }
    let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
    // pedido de 02/12/2026: com a tecla Windows trocada por F13 no registro (Scancode Map), o F13 físico é o Win do WacOS
    // e o Windows nunca recebe um Win de verdade (sem Iniciar); combinações do Windows ganham um Win injetado
    let vk = if k.vkCode == 0x7C && TECLA_F13.load(Ordering::Relaxed) { VK_LWIN.0 as u32 } else { k.vkCode };
    let down = w.0 == WM_KEYDOWN as usize || w.0 == WM_SYSKEYDOWN as usize;
    let ours = k.dwExtraInfo == KEY_MARK;
    if remap_mac_keyboard(k, down) {
        return LRESULT(1); // PR #339
    }
    let st = kb();
    if w.0 == WM_KEYDOWN as usize && vk == VK_CAPITAL.0 as u32 {
        ilha::caps_lock(); // Ilha Dinâmica: aviso do Caps Lock
    }
    let locked = bloqueio::active();
    if VOLUME_KEYS.load(Ordering::Relaxed) && !locked && !ours {
        // F14/F15: as teclas de brilho do teclado do Mac (sem tela com brilho, passam: são teclas de macro comuns)
        if (vk == VK_F14.0 as u32 || vk == VK_F15.0 as u32) && !central::sem_brilho() {
            if down {
                post(WM_APP_VOLUME, vk as usize, 0);
            }
            return LRESULT(1);
        }
        if vk == VK_VOLUME_UP.0 as u32 || vk == VK_VOLUME_DOWN.0 as u32 || vk == VK_VOLUME_MUTE.0 as u32 {
            if down {
                let fino = down_now(VK_SHIFT) && down_now(VK_MENU);
                post(WM_APP_VOLUME, vk as usize, fino as isize);
            }
            return LRESULT(1);
        }
    }
    if !locked {
        // issue #50: Alt+Espaço ou Ctrl+Espaço abrem o Spotlight (quando escolhidos em Ajustes > Spotlight)
        let sa = SPOT_ATALHO.load(Ordering::Relaxed);
        if sa != 0 && !ours && vk == VK_SPACE.0 as u32 {
            let alt = k.flags.0 & LLKHF_ALTDOWN.0 != 0;
            let (ctrl, shift) = (down_now(VK_CONTROL), down_now(VK_SHIFT));
            let win = down_now(VK_LWIN) || down_now(VK_RWIN);
            let combina = !shift && !win && if sa == 1 { alt && !ctrl } else { ctrl && !alt };
            if down && combina {
                if !st.spot_segura {
                    if alt {
                        inject(0xE8, false); // a tecla muda: o Alt solto não vira um "Alt sozinho"
                        inject(0xE8, true);
                    }
                    post(WM_APP_SPOTLIGHT, 0, 0);
                }
                st.spot_segura = true;
                return LRESULT(1);
            }
            if !down && st.spot_segura {
                st.spot_segura = false;
                return LRESULT(1);
            }
        }
        // teclas de mídia (issue #37): o comando vai à sessão de mídia atual
        if !ours && [VK_MEDIA_PLAY_PAUSE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP].iter().any(|v| v.0 as u32 == vk) {
            if down {
                post(WM_APP_VOLUME, vk as usize, 0);
            }
            return LRESULT(1);
        }
    }
    if locked {
        // tela travada: nada de Iniciar, Alt+Tab, Ctrl+Esc, Alt+Esc, Alt+F4
        let alt = k.flags.0 & LLKHF_ALTDOWN.0 != 0;
        let ctrl = down_now(VK_CONTROL);
        if vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32 || vk == VK_APPS.0 as u32 {
            st.win_down = false;
            return LRESULT(1);
        }
        if (alt && [VK_TAB, VK_ESCAPE, VK_F4, VK_SPACE].iter().any(|v| v.0 as u32 == vk)) || (ctrl && vk == VK_ESCAPE.0 as u32) {
            return LRESULT(1);
        }
        ALT_TAB.store(false, Ordering::Relaxed);
        return next();
    }
    // a tecla Windows deixada para o Windows (tecla_windows_launchpad=0) não leva junto o Alt+Tab do Mac (o seletor do
    // Windows aparecia e parecia o WacOS falhando)
    let full = FULL_HOOK.load(Ordering::Relaxed);
    if ours || (!full && !ALT_TAB_SEMPRE.load(Ordering::Relaxed)) {
        return next();
    }
    let is = |v: VIRTUAL_KEY| vk == v.0 as u32;
    let win = full && (is(VK_LWIN) || is(VK_RWIN));
    // issue #60: o "soltar" do Win às vezes não passa por aqui (UAC, Ctrl+Alt+Del): vale o estado real
    if !win && st.win_down && !st.win_segurado && !down_now(VK_LWIN) && !down_now(VK_RWIN) {
        st.win_down = false;
        st.win_injetado = false;
        st.cap_key = 0;
        st.mac_key_vk = 0;
    }
    if ALT_TAB.load(Ordering::Relaxed) && !is(VK_LMENU) && !is(VK_RMENU) && !is(VK_MENU) && !down_now(VK_MENU) {
        ALT_TAB.store(false, Ordering::Relaxed);
        post(WM_APP_SWITCH_END, 0, 0);
    }
    let mods = || down_now(VK_CONTROL) || down_now(VK_SHIFT) || down_now(VK_MENU);
    let (ctrl, shift, alt) = (down_now(VK_CONTROL), down_now(VK_SHIFT), down_now(VK_MENU));
    // issue #568: os atalhos escolhidos pelo usuário valem antes dos fixos
    let tecla_mod = [VK_LWIN, VK_RWIN, VK_LCONTROL, VK_RCONTROL, VK_CONTROL, VK_LMENU, VK_RMENU, VK_MENU, VK_LSHIFT, VK_RSHIFT, VK_SHIFT].iter().any(|v| v.0 as u32 == vk);
    if !tecla_mod {
        if !down && TECLA_PROPRIA.load(Ordering::Relaxed) == vk {
            TECLA_PROPRIA.store(0, Ordering::Relaxed);
            return LRESULT(1);
        }
        if down {
            let m = (ctrl as u8 * crate::teclas::CTRL) | (alt as u8 * crate::teclas::ALT) | (shift as u8 * crate::teclas::SHIFT) | ((st.win_down || down_now(VK_LWIN) || down_now(VK_RWIN)) as u8 * crate::teclas::WIN);
            if let Some(a) = crate::teclas::procura(m, vk) {
                if TECLA_PROPRIA.swap(vk, Ordering::Relaxed) != vk {
                    if alt && m & crate::teclas::WIN == 0 {
                        inject(0xE8, false); // a tecla muda: o Alt solto não vira um "Alt sozinho" no app da frente
                        inject(0xE8, true);
                    }
                    dispara_acao(a);
                }
                if st.win_down {
                    st.win_combo = true;
                    st.win_eaten = true; // o Iniciar não abre ao soltar o Win
                }
                return LRESULT(1);
            }
        }
    }
    if win {
        // Segura o Win no gancho (sem mandar para o Windows): evita completamente o Iniciar do Windows abrir junto
        // com Spotlight/Launchpad e impede que o Win+Espaço troque o idioma. Se vier uma combinação do Windows
        // (Win+V, Win+., Win+L, etc.), injetamos o Win DOWN na hora certa (linhas abaixo).
        if down {
            if !st.win_down {
                let painel = crate::launchpad::is_open() || crate::spotlight::is_open();
                *st = Kb {
                    win_down: true,
                    win_combo: mods(),
                    win_vk: vk,
                    win_at: k.time,
                    cap_key: st.cap_key,
                    mac_key_vk: st.mac_key_vk,
                    spot_segura: st.spot_segura,
                    win_engolido: painel,
                    win_segurado: !painel,
                    win_injetado: false,
                    ..Default::default()
                };
            }
            if st.win_engolido || st.win_segurado {
                return LRESULT(1);
            }
            if st.win_injetado {
                return LRESULT(1); // já injetamos Win DOWN para a combinação; ignora repetições
            }
            return next();
        }
        if st.win_down {
            st.win_down = false;
            if st.win_injetado {
                st.win_injetado = false;
                inject(st.win_vk, true);
                return LRESULT(1);
            }
            if st.win_engolido || st.win_segurado {
                // o Windows nunca viu este Win: basta engolir o soltar (zero Iniciar do Windows!)
                st.win_segurado = false;
                let ja_fechou = GetTickCount().wrapping_sub(crate::shell::FECHADO_PELO_WIN.load(Ordering::Relaxed)) < 700;
                if !ja_fechou && !st.win_combo && k.time.wrapping_sub(st.win_at) <= 1000 {
                    dispara_acao(crate::teclas::win_sozinha());
                }
                return LRESULT(1);
            }
            if !st.win_combo && k.time.wrapping_sub(st.win_at) <= 1000 {
                dispara_acao(crate::teclas::win_sozinha());
            }
            if st.win_passed && !st.win_eaten {
                return next();
            }
            inject(0xE8, false);
            inject(0xE8, true);
            inject(vk, true);
            return LRESULT(1);
        }
        // Stray Win UP without a matching passed Win DOWN: swallow so Windows never pops Start Menu on release
        return LRESULT(1);
    }
    let sa = SPOT_ATALHO.load(Ordering::Relaxed);
    let eat = |st: &mut Kb| {
        st.win_combo = true;
        st.win_eaten = true;
    };
    // issue #360: com um jogo na frente (modo jogo), o Alt+Tab fica com o Windows, que sabe tirar o jogo da tela cheia.
    // issue #474: e fica com ele até soltar o Alt. O seletor do Windows vira a janela da frente, o jogo "sai da frente" e,
    // no Tab seguinte, o nosso abria também (os dois juntos)
    static ALT_TAB_WIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // o Alt solto, ou um Alt novo apertado (o soltar pode ter ido para outra área de trabalho, como a do UAC): de novo nosso
    static ALT_SEGURO: AtomicBool = AtomicBool::new(false);
    if is(VK_LMENU) || is(VK_RMENU) || is(VK_MENU) {
        if !down || !ALT_SEGURO.load(Ordering::Relaxed) {
            ALT_TAB_WIN.store(false, Ordering::Relaxed);
        }
        ALT_SEGURO.store(down, Ordering::Relaxed);
    }
    if SELETOR_MAC.load(Ordering::Relaxed) && is(VK_TAB) && down && !st.win_down && alt && !ctrl && !ALT_TAB.load(Ordering::Relaxed) && (ALT_TAB_WIN.load(Ordering::Relaxed) || crate::jogo::na_frente()) {
        if !ALT_TAB_WIN.swap(true, Ordering::Relaxed) {
            log_fora("Alt+Tab com o Windows: jogo na frente (issue #360)".into());
        }
        return next();
    }
    if SELETOR_MAC.load(Ordering::Relaxed) && is(VK_TAB) && down && !st.win_down && alt && !ctrl && (ALT_TAB.load(Ordering::Relaxed) || !crate::jogo::na_frente()) {
        // Alt+Tab: o seletor de apps do Mac. A tecla muda evita que o app da frente veja um Alt sozinho ao soltar
        if !ALT_TAB.load(Ordering::Relaxed) {
            inject(0xE8, false);
            inject(0xE8, true);
        }
        ALT_TAB.store(true, Ordering::Relaxed);
        post(WM_APP_SWITCH, if shift { usize::MAX } else { 1 }, 0);
        return LRESULT(1);
    }
    if ALT_TAB.load(Ordering::Relaxed) && down && ['Q' as u32, 'H' as u32, VK_ESCAPE.0 as u32, VK_LEFT.0 as u32, VK_RIGHT.0 as u32].contains(&vk) {
        if is(VK_ESCAPE) {
            ALT_TAB.store(false, Ordering::Relaxed);
        }
        post(WM_APP_SWITCH_KEY, vk as usize, 0);
        return LRESULT(1);
    }
    if ALT_TAB.load(Ordering::Relaxed) && !down && (is(VK_LMENU) || is(VK_RMENU) || is(VK_MENU)) {
        ALT_TAB.store(false, Ordering::Relaxed);
        post(WM_APP_SWITCH_END, 0, 0); // o Alt solto segue para o Windows normalmente
        return next();
    }
    if !full {
        return next(); // só o Alt+Tab: o resto (tecla Windows e atalhos) fica com o Windows
    }
    if is(VK_ESCAPE) && down && ctrl && shift && !alt {
        post(WM_APP_MONITOR, 0, 0); // Ctrl+Shift+Esc: o nosso Monitor de Atividade
        return LRESULT(1);
    }
    if is(VK_ESCAPE) && down && ctrl && alt && !shift {
        post(WM_APP_MONITOR, 1, 0); // Ctrl+Alt+Esc: Forçar Encerrar
        return LRESULT(1);
    }
    if is(VK_SPACE) && st.win_down && (!st.win_combo || st.win_eaten) && sa == 0 {
        // Win+Espaço: o Spotlight (Cmd+Espaço no Mac)
        if down && !st.space_held {
            post(WM_APP_SPOTLIGHT, 0, 0);
        }
        st.space_held = down;
        eat(st);
        return LRESULT(1);
    }
    if is(VK_TAB) && st.win_down && (!st.win_combo || st.win_eaten) {
        // Win+Tab: o Mission Control
        if down && !st.tab_held {
            post(WM_APP_MISSION, 0, 0);
        }
        st.tab_held = down;
        eat(st);
        return LRESULT(1);
    }
    if st.win_down && down && (is(VK_F12) || is(VK_F8)) && liquid::leopard() {
        // Leopard: Win+F12 = Dashboard, Win+F8 = Spaces
        let open_panel = RegisterWindowMessageW(w!("ShellAbrirPainel"));
        post(open_panel, if is(VK_F12) { 16 } else { 17 }, 0);
        eat(st);
        return LRESULT(1);
    }
    if st.win_down && down && !st.win_combo && vk == 'S' as u32 && !shift && !ctrl && !alt && SIRI_PRONTA.load(Ordering::Relaxed) {
        eat(st);
        post(WM_APP_SIRI, 0, 0); // Win+S: a Siri
        return LRESULT(1);
    }
    if st.win_down && down && !st.win_combo && vk == 'J' as u32 && !shift && !ctrl && !alt && crate::ilha::ia_on() {
        eat(st);
        crate::ilha::assistente(); // Win+J: a IA da Ilha ouve (pedido de 01/12/2026, "estilo Jarvis"); de novo enquanto ouve, desiste
        return LRESULT(1);
    }
    if st.win_down && down && !st.win_combo && vk == 'I' as u32 {
        eat(st);
        post(WM_APP_SETTINGS, 0, 0); // Win+I: o nosso Ajustes do Sistema
        return LRESULT(1);
    }
    if st.win_down && down && (vk == 'A' as u32 || vk == 'N' as u32) && !shift && !ctrl && !alt {
        // issue #173: Win+A abre a nossa Central de Controle e Win+N a Central de Notificações (no lugar das
        // Configurações Rápidas e da central do Windows 11). A repetição da tecla segurada também é engolida: com o
        // "!win_combo" do C++ ela passava para o Windows e abria a central dele junto (teste ao vivo, 27/11/2026)
        if !st.win_combo {
            let open_panel = RegisterWindowMessageW(w!("ShellAbrirPainel"));
            post(open_panel, if vk == 'A' as u32 { 9 } else { 10 }, 0);
        }
        eat(st);
        return LRESULT(1);
    }
    if st.win_down && down && (is(VK_LEFT) || is(VK_RIGHT)) && !ctrl && !shift && !alt {
        // Win+←/→: metade da tela (o encaixe do Windows fica desligado enquanto o Shell roda)
        if !st.win_combo {
            eat(st);
        }
        post(WM_APP_SNAP, vk as usize, 0);
        return LRESULT(1);
    }
    if st.win_down && down && !st.win_combo && (is(VK_UP) || is(VK_DOWN)) && !GetPropW(GetForegroundWindow(), w!("MacJanela")).is_invalid() {
        eat(st);
        post(WM_APP_SNAP, vk as usize, 0);
        return LRESULT(1);
    }
    if st.win_down && down && vk == 'Q' as u32 && ctrl && !alt {
        // Ctrl+Win+Q: bloquear (Control+Command+Q do Mac)
        if !st.win_combo {
            eat(st);
        }
        post(WM_APP_LOCK, 0, 0);
        return LRESULT(1);
    }
    if st.win_down && (is(VK_UP) || is(VK_DOWN)) && ctrl && !alt && !shift {
        // Ctrl+Win+↑ / ↓: Mission Control / Exposé do app da frente
        if down && st.mac_key_vk != vk {
            post(if is(VK_UP) { WM_APP_MISSION } else { WM_APP_EXPOSE }, 0, 0);
        }
        st.mac_key_vk = if down { vk } else { 0 };
        if !st.win_combo {
            eat(st);
        }
        return LRESULT(1);
    }
    if st.mac_key_vk != 0 && vk == st.mac_key_vk && !down {
        st.mac_key_vk = 0;
        return LRESULT(1);
    }
    if MAC_KEYS.load(Ordering::Relaxed) && st.win_down && down && (!st.win_combo || st.win_eaten) && (vk == 'Q' as u32 || (vk == 'H' as u32 && !WIN_H_VOZ.load(Ordering::Relaxed)) || vk == 'W' as u32) && !ctrl && !shift && !alt {
        // Win+Q encerra o app da frente, Win+H oculta, Win+W fecha a janela (como Cmd no Mac)
        if st.mac_key_vk != vk {
            post(WM_APP_MACKEY, vk as usize, 0);
        }
        st.mac_key_vk = vk;
        eat(st);
        return LRESULT(1);
    }
    if MAC_KEYS.load(Ordering::Relaxed) && st.win_down && down && vk == 'F' as u32 && !shift && !alt && {
        let mut c = [0u16; 32];
        let f = GetForegroundWindow();
        let n = if f.0.is_null() { 0 } else { GetClassNameW(f, &mut c).max(0) as usize };
        n > 0 && comum::from_w(&c[..n]) == "QuickTimeJanela"
    } {
        // issue #155: Cmd+F e Ctrl+Cmd+F (Win+F e Ctrl+Win+F) põem o QuickTime em tela cheia; antes o Windows ficava
        // com o Win+F (Hub de Comentários) e nada acontecia. O mesmo aviso que o botão de tela cheia manda.
        if st.mac_key_vk != vk {
            let _ = PostMessageW(GetForegroundWindow(), WM_KEYDOWN, WPARAM('F' as usize), LPARAM(1));
        }
        st.mac_key_vk = vk;
        st.win_combo = true;
        st.win_eaten = true;
        return LRESULT(1);
    }
    if st.cap_key != 0 && vk == st.cap_key && !down {
        st.cap_key = 0; // fim do atalho da Captura de Tela: a tecla solta também é nossa
        return LRESULT(1);
    }
    if st.win_down && down && shift && !alt && ['3' as u32, '4' as u32, '5' as u32, 'S' as u32].contains(&vk) && CAPTURA_EXE.load(Ordering::Relaxed) {
        // Win+Shift+3/4/5 e Win+Shift+S: a nossa Captura de Tela; com Ctrl, só área de transferência
        eat(st);
        if st.cap_key != vk {
            st.cap_key = vk;
            let kind = if vk == 'S' as u32 { 4 } else { vk - '0' as u32 };
            post(WM_APP_CAPTURA, kind as usize, ctrl as isize);
        }
        return LRESULT(1);
    }
    if st.win_down && down && vk == 'S' as u32 && shift && !ctrl && mesa::standalone() {
        post(WM_APP_WINKEY, 'S' as usize, 0); // Win+Shift+S sem a nossa Captura e sem o Explorador
        return LRESULT(1);
    }
    if st.win_down && down && !st.win_combo && (vk == 'E' as u32 || vk == 'D' as u32) && !shift && !ctrl {
        // Win+E (Finder) e Win+D (mostrar a mesa) são sempre nossos
        eat(st);
        post(WM_APP_WINKEY, vk as usize, 0);
        return LRESULT(1);
    }
    if st.win_down && down && !st.win_combo && mesa::standalone() && vk == 'R' as u32 {
        eat(st);
        post(WM_APP_WINKEY, vk as usize, 0); // sem o Explorador ninguém trata o Win+R
        return LRESULT(1);
    }
    if st.win_down && down && !tecla_mod && (!st.win_combo || st.win_segurado) {
        // combinação do Windows (Win+V, Win+., Win+L, Win+R...): injeta o Win segurado + a tecla agora
        st.win_combo = true;
        st.win_passed = true;
        if st.win_segurado {
            st.win_segurado = false;
            st.win_injetado = true;
            inject(st.win_vk, false);
            inject(vk, false);
            return LRESULT(1);
        }
    }
    next()
}
/// issue #568: a ação de um atalho escolhido pelo usuário (código = índice em teclas::ACOES + 1). Só avisos postados:
/// o gancho não pode demorar
fn dispara_acao(a: u8) {
    unsafe {
        let painel = || RegisterWindowMessageW(w!("ShellAbrirPainel"));
        match a {
            1 => post(WM_APP_LAUNCHPAD, 0, 0),
            2 => post(WM_APP_SPOTLIGHT, 0, 0),
            3 => post(WM_APP_MISSION, 0, 0),
            4 => post(WM_APP_SIRI, 0, 0),
            5 => crate::ilha::assistente(),
            6 => post(painel(), 9, 0),
            7 => post(painel(), 10, 0),
            8 => post(WM_APP_SETTINGS, 0, 0),
            9 => post(WM_APP_WINKEY, 'E' as usize, 0),
            10 => post(WM_APP_WINKEY, 'D' as usize, 0),
            11 => post(WM_APP_CAPTURA, 5, 0),
            12 => post(WM_APP_MONITOR, 0, 0),
            13 => post(WM_APP_LOCK, 0, 0),
            _ => {}
        }
    }
}
/// a tecla do atalho próprio apertada: o soltar dela também é nosso (o app da frente não vê só a metade)
static TECLA_PROPRIA: AtomicU32 = AtomicU32::new(0);
/// log de fora do gancho (escrever no disco dentro dele pode estourar o LowLevelHooksTimeout)
fn log_fora(t: String) {
    std::thread::spawn(move || log!("{t}"));
}
static KEY_TID: AtomicU32 = AtomicU32::new(0);
const WM_REPOR_GANCHO: u32 = WM_APP + 99;
fn poe_gancho() {
    unsafe {
        let velho = KB_HOOK.load(Ordering::Relaxed);
        let h = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default(), 0).unwrap_or_default();
        KB_HOOK.store(h.0 as isize, Ordering::Relaxed);
        if velho != 0 {
            let _ = UnhookWindowsHookEx(HHOOK(velho as *mut _)); // já tirado pelo Windows: só falha
        }
    }
}
/// a janela da frente é de um processo elevado (o gancho de um Shell sem elevação não recebe as teclas dela: UIPI)
fn frente_elevada() -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let ph = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut nome = [0u16; 260];
        let mut n = nome.len() as u32;
        let _ = QueryFullProcessImageNameW(ph, PROCESS_NAME_WIN32, PWSTR(nome.as_mut_ptr()), &mut n);
        let exe = String::from_utf16_lossy(&nome[..n as usize]).rsplit('\\').next().unwrap_or("").to_string();
        let mut tok = HANDLE::default();
        let mut elevado = false;
        if comum::windows::Win32::System::Threading::OpenProcessToken(ph, comum::windows::Win32::Security::TOKEN_QUERY, &mut tok).is_ok() {
            let mut e = comum::windows::Win32::Security::TOKEN_ELEVATION::default();
            let mut got = 0u32;
            elevado = comum::windows::Win32::Security::GetTokenInformation(tok, comum::windows::Win32::Security::TokenElevation, Some(&mut e as *mut _ as *mut _), 4, &mut got).is_ok() && e.TokenIsElevated != 0;
            let _ = CloseHandle(tok);
        } else {
            elevado = GetLastError() == ERROR_ACCESS_DENIED; // a ficha de um elevado não abre daqui
        }
        let _ = CloseHandle(ph);
        elevado.then_some(exe)
    }
}
/// Vigia do gancho (pedido de 02/12/2026: o Alt+Tab do Windows aparecia às vezes). O Windows tira um gancho de teclado
/// que demora mais que o LowLevelHooksTimeout UMA vez, sem avisar, e daí em diante o Alt+Tab e a tecla Windows eram dele
/// até reiniciar o Shell. A mesma thread recebe o Raw Input do teclado (chega mesmo com outro app na frente): tecla
/// apertada que chega aqui sem ter passado pelo gancho = gancho fora; ele é posto de novo e o log diz o porquê.
static WIN_SOZINHO: AtomicBool = AtomicBool::new(false);
static ULTIMO_WIN: AtomicU32 = AtomicU32::new(0);
/// o Launchpad/Spotlight estava aberto quando o Win desceu: esse Win era para fechar, não para abrir de novo
static PAINEL_NO_WIN: AtomicBool = AtomicBool::new(false);
/// pedido de 02/12/2026 ("remova o atalho do próprio Windows para abrir o Iniciar"): com a tecla Windows do WacOS, o
/// Iniciar/Pesquisa do Windows que vier à frente até 1,5 s depois de um Win sozinho é fechado na hora; se nem o
/// Launchpad nem o Spotlight abriu (o gancho não viu a tecla), a ação do Win é feita aqui
/// pedido de 02/12/2026: no modo escuro de apps do Windows, o Painel de Controle NVIDIA marca o diálogo da lista "Select a
/// Task" (filho #32770) como janela em camadas e nunca lhe dá opacidade, e ele sai todo preto. Dar opacidade total a esses
/// filhos em camadas faz a lista aparecer (testado: SetLayeredWindowAttributes de fora funciona)
unsafe fn conserta_nvidia(top: HWND) {
    unsafe extern "system" fn filho(h: HWND, _: LPARAM) -> BOOL {
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let st = GetWindowLongW(h, GWL_STYLE) as u32;
        if ex & WS_EX_LAYERED.0 != 0 && st & WS_CHILD.0 != 0 {
            let (mut k, mut a, mut f) = (COLORREF(0), 0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
            if GetLayeredWindowAttributes(h, Some(&mut k), Some(&mut a), Some(&mut f)).is_err() || (f.0 & LWA_ALPHA.0 != 0 && a == 0) {
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
                let _ = RedrawWindow(h, None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME);
            }
        }
        TRUE
    }
    let _ = EnumChildWindows(top, Some(filho), LPARAM(0));
}
unsafe extern "system" fn iniciar_evento(_: HWINEVENTHOOK, _ev: u32, h: HWND, obj: i32, _: i32, _: u32, _: u32) {
    if obj != 0 || h.0.is_null() {
        return;
    }
    {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if crate::apps::exe_of_pid(pid).to_lowercase().ends_with("nvcplui.exe") {
            conserta_nvidia(h);
            let hh = h.0 as isize;
            std::thread::spawn(move || {
                for _ in 0..3 {
                    std::thread::sleep(std::time::Duration::from_millis(700)); // a lista é criada um pouco depois
                    conserta_nvidia(HWND(hh as *mut _));
                }
            });
            return;
        }
    }
    if !FULL_HOOK.load(Ordering::Relaxed) {
        return;
    }
    if GetTickCount().wrapping_sub(ULTIMO_WIN.load(Ordering::Relaxed)) > 1500 {
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, Some(&mut pid));
    let exe = crate::apps::exe_of_pid(pid).to_lowercase();
    if !(exe.ends_with("startmenuexperiencehost.exe") || exe.ends_with("searchhost.exe")) {
        return;
    }
    ULTIMO_WIN.store(0, Ordering::Relaxed);
    log_fora("teclado: o Iniciar/Pesquisa do Windows abriu com o Win; fechado".into());
    crate::spotlight::fecha_iniciar_windows();
    if !PAINEL_NO_WIN.load(Ordering::Relaxed) && !crate::launchpad::is_open() && !crate::spotlight::is_open() {
        dispara_acao(crate::teclas::win_sozinha());
    }
}
unsafe extern "system" fn vigia_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    if m != WM_INPUT {
        return DefWindowProcW(h, m, w_, l);
    }
    let mut buf = [0u8; 64];
    let mut n = buf.len() as u32;
    let hdr = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    if GetRawInputData(HRAWINPUT(l.0 as *mut _), RID_INPUT, Some(buf.as_mut_ptr() as *mut _), &mut n, hdr) == u32::MAX || n < hdr {
        return DefWindowProcW(h, m, w_, l);
    }
    let ri = &*(buf.as_ptr() as *const RAWINPUT);
    if ri.header.dwType != RIM_TYPEKEYBOARD.0 {
        return DefWindowProcW(h, m, w_, l);
    }
    let kb = ri.data.keyboard;
    let solta = kb.Flags as u32 & RI_KEY_BREAK != 0;
    // pedido de 02/12/2026: o Win sozinho (desceu e subiu sem outra tecla), visto pelo Raw Input mesmo quando o gancho não
    // o viu. O vigia do Iniciar (iniciar_evento) fecha o Iniciar/Pesquisa do Windows que abrir logo depois dele
    if kb.VKey != 0xFF && kb.VKey != 0xE8 {
        let e_win = kb.VKey == VK_LWIN.0 || kb.VKey == VK_RWIN.0;
        if e_win && !solta {
            if !WIN_SOZINHO.swap(true, Ordering::Relaxed) {
                PAINEL_NO_WIN.store(crate::launchpad::is_open() || crate::spotlight::is_open(), Ordering::Relaxed);
            }
        } else if e_win && solta {
            if WIN_SOZINHO.swap(false, Ordering::Relaxed) {
                ULTIMO_WIN.store(GetTickCount(), Ordering::Relaxed);
            }
        } else if !solta {
            WIN_SOZINHO.store(false, Ordering::Relaxed);
        }
    }
    // teclas falsas (0xFF) e as nossas injetadas (a tecla muda 0xE8) não contam
    if solta || kb.VKey == 0xFF || kb.VKey == 0xE8 || ri.header.hDevice.0.is_null() {
        return DefWindowProcW(h, m, w_, l);
    }
    let t = GetMessageTime() as u32;
    let visto = GANCHO_VISTO.load(Ordering::Relaxed);
    // o gancho roda antes do Raw Input desta mesma tecla (mesma thread): visto há mais de 300 ms = não passou por ele
    if (t.wrapping_sub(visto) as i32) <= 300 {
        return DefWindowProcW(h, m, w_, l);
    }
    // build-63 (#539 #530 #535): repor o gancho a cada duas teclas perdidas punha o WacOS na frente de outras
    // ferramentas com gancho próprio (ExplorerPatcher, PowerToys, AutoHotkey), que comem algumas teclas antes dele, e a
    // tecla Windows virava Launchpad + Iniciar. Agora só um gancho morto de verdade é reposto: 8+ teclas físicas seguidas,
    // ao longo de 2 s ou mais, sem o gancho ver nenhuma tecla nesse tempo
    static FALTAS: AtomicU32 = AtomicU32::new(0);
    static FALTA_DESDE: AtomicU32 = AtomicU32::new(0);
    static VISTO_NA_1A: AtomicU32 = AtomicU32::new(0);
    static ULT_LOG: AtomicU32 = AtomicU32::new(0);
    static ULT_POS: AtomicU32 = AtomicU32::new(0);
    let alt_tab = kb.VKey == VK_TAB.0 && GetAsyncKeyState(VK_MENU.0 as i32) < 0;
    let agora = GetTickCount();
    if let Some(exe) = frente_elevada() {
        FALTAS.store(0, Ordering::Relaxed);
        if alt_tab && agora.wrapping_sub(ULT_LOG.load(Ordering::Relaxed)) > 10000 {
            ULT_LOG.store(agora, Ordering::Relaxed);
            log_fora(format!("teclado: {exe} (de administrador) na frente: o Windows não passa as teclas dela ao Shell; o Alt+Tab foi o do Windows"));
        }
        return DefWindowProcW(h, m, w_, l);
    }
    // a sequência recomeça se o gancho viu qualquer tecla desde a primeira falta (então ele está vivo)
    if FALTAS.load(Ordering::Relaxed) == 0 || VISTO_NA_1A.load(Ordering::Relaxed) != visto {
        FALTAS.store(0, Ordering::Relaxed);
        FALTA_DESDE.store(t, Ordering::Relaxed);
        VISTO_NA_1A.store(visto, Ordering::Relaxed);
    }
    let f = FALTAS.fetch_add(1, Ordering::Relaxed) + 1;
    // build-65: o Win físico que não passou pelo gancho vai inteiro para o Windows e abre o Iniciar junto com o
    // Launchpad/Spotlight; quem só aperta o Win nunca chegava às 8 teclas: um Win perdido já repõe (a cada 10 s no máximo)
    let win = kb.VKey == VK_LWIN.0 || kb.VKey == VK_RWIN.0;
    let morto = (f >= 8 && t.wrapping_sub(FALTA_DESDE.load(Ordering::Relaxed)) >= 2000 && agora.wrapping_sub(ULT_POS.load(Ordering::Relaxed)) > 30000)
        || (win && agora.wrapping_sub(ULT_POS.load(Ordering::Relaxed)) > 10000);
    if morto {
        ULT_POS.store(agora, Ordering::Relaxed);
        FALTAS.store(0, Ordering::Relaxed);
        let tid = KEY_TID.load(Ordering::Relaxed);
        if tid != 0 {
            let _ = PostThreadMessageW(tid, WM_REPOR_GANCHO, WPARAM(0), LPARAM(0));
        }
        GANCHO_VISTO.store(agora, Ordering::Relaxed);
        log_fora(format!("teclado: o gancho do teclado parou de receber as teclas ({f} seguidas sem ele): posto de novo"));
    }
    DefWindowProcW(h, m, w_, l)
}
fn key_thread() {
    shell::thread_de_gancho();
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        KEY_TID.store(GetCurrentThreadId(), Ordering::Relaxed);
    }
    poe_gancho();
    unsafe {
        // o vigia do Iniciar do Windows (pedido de 02/12/2026) numa thread só dele: a cada troca de janela da frente ele
        // pergunta o programa dela, e isso na thread do gancho do teclado o atrasava (o Windows pulava a tecla seguinte)
        std::thread::spawn(|| {
            let _ = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(iniciar_evento), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                DispatchMessageW(&m);
            }
        });
        // Raw Input watchdog runs on its own thread so frente_elevada() (OpenProcess/OpenProcessToken) never stalls WH_KEYBOARD_LL
        std::thread::spawn(|| {
            let hi = GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(vigia_proc), hInstance: hi, lpszClassName: w!("ShellVigiaTeclado"), ..Default::default() });
            if let Ok(v) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("ShellVigiaTeclado"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, hi, None) {
                let d = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: v };
                if RegisterRawInputDevices(&[d], std::mem::size_of::<RAWINPUTDEVICE>() as u32).is_err() {
                    log_fora("teclado: sem o vigia do gancho (Raw Input recusado)".into());
                }
            }
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                DispatchMessageW(&m);
            }
        });
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            if m.hwnd.0.is_null() && m.message == WM_REPOR_GANCHO {
                poe_gancho();
                continue;
            }
            DispatchMessageW(&m);
        }
        let h = KB_HOOK.load(Ordering::Relaxed);
        if h != 0 {
            let _ = UnhookWindowsHookEx(HHOOK(h as *mut _));
        }
    }
}
// ---- barra de tarefas do Windows: escondida enquanto o Shell roda
fn is_win_bar(h: HWND) -> bool {
    let c = shell::class_name(h);
    (c == "Shell_TrayWnd" || c == "Shell_SecondaryTrayWnd") && !apps::is_shell_window(h)
}
fn hide_taskbars() {
    unsafe extern "system" fn cb(h: HWND, _: LPARAM) -> BOOL {
        if is_win_bar(h) {
            // sem esperar o Explorador: travado ou subindo, ele segurava o Shell aqui
            if IsWindowVisible(h).as_bool() {
                let _ = ShowWindowAsync(h, SW_HIDE);
            }
            let mut v = HIDDEN_BARS.lock().unwrap();
            if !v.contains(&(h.0 as isize)) {
                v.push(h.0 as isize);
            }
        }
        TRUE
    }
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(0));
    }
}
/// a barra que o Explorador mostra de novo some na hora (issue #40)
unsafe extern "system" fn on_barra_windows(_: HWINEVENTHOOK, _: u32, h: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if obj != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 || QUITTING.load(Ordering::Relaxed) || h.0.is_null() || !is_win_bar(h) {
        return;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, Some(&mut pid));
    if pid == GetCurrentProcessId() {
        return;
    }
    let _ = ShowWindowAsync(h, SW_HIDE);
    let mut v = HIDDEN_BARS.lock().unwrap();
    if !v.contains(&(h.0 as isize)) {
        v.push(h.0 as isize);
    }
}
fn show_taskbars() {
    unsafe {
        for h in HIDDEN_BARS.lock().unwrap().drain(..) {
            let h = HWND(h as *mut _);
            if IsWindow(h).as_bool() {
                let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
            }
        }
        // issue #37: o Explorador que reiniciou com o Shell aberto cria uma barra nova: toda barra escondida volta
        unsafe extern "system" fn cb(h: HWND, _: LPARAM) -> BOOL {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if is_win_bar(h) && !IsWindowVisible(h).as_bool() && pid != GetCurrentProcessId() {
                let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
            }
            TRUE
        }
        let _ = EnumWindows(Some(cb), LPARAM(0));
    }
}
fn tell_explorer_tray() {
    std::thread::spawn(|| unsafe {
        unsafe extern "system" fn cb(h: HWND, _: LPARAM) -> BOOL {
            if shell::class_name(h) == "Shell_TrayWnd" && !apps::is_shell_window(h) {
                let _ = SendMessageTimeoutW(h, WM_SETTINGCHANGE, WPARAM(0), LPARAM(w!("TraySettings").0 as isize), SMTO_ABORTIFHUNG, 1000, None);
            }
            TRUE
        }
        let _ = EnumWindows(Some(cb), LPARAM(0));
    });
}
fn estado_da_barra(set: bool, estado: usize) -> usize {
    let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, lParam: LPARAM(estado as isize), ..Default::default() };
    unsafe { SHAppBarMessage(if set { ABM_SETSTATE } else { ABM_GETSTATE }, &mut d) }
}
/// issue #37: barra do Windows em "ocultar automaticamente" brigava pela área de trabalho: desligado enquanto o Shell roda
fn ocultar_automatico_off() {
    if shell::foto() {
        return;
    }
    let st = estado_da_barra(false, 0);
    if st & ABS_AUTOHIDE as usize == 0 {
        return;
    }
    if shell::setting("barra_windows_ocultar_antes", "").is_empty() {
        shell::set_setting("barra_windows_ocultar_antes", &st.to_string());
    }
    estado_da_barra(true, st & !(ABS_AUTOHIDE as usize));
    log!("barra do Windows: ocultar automaticamente desligado enquanto o Shell roda (estado {st})");
}
fn ocultar_automatico_restore() {
    let before = shell::setting("barra_windows_ocultar_antes", "");
    if before.is_empty() {
        return;
    }
    estado_da_barra(true, before.parse().unwrap_or(0));
    shell::set_setting("barra_windows_ocultar_antes", "");
    log!("barra do Windows: ocultar automaticamente devolvido (estado {before})");
}
fn reg_dword(key: &str, name: &str) -> Option<u32> {
    let mut v = 0u32;
    let mut cb = 4u32;
    let (k, n) = (wz(key), wz(name));
    unsafe { RegGetValueW(HKEY_CURRENT_USER, pc(&k), pc(&n), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as *mut _), Some(&mut cb)).ok().ok()? };
    Some(v)
}
fn set_reg_dword(key: &str, name: &str, v: u32) -> bool {
    let (k, n) = (wz(key), wz(name));
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, pc(&k), pc(&n), REG_DWORD.0, Some(&v as *const _ as *const _), 4).is_ok() }
}
/// barra do Windows nos outros monitores: desliga "Mostrar a barra de tarefas em todos os monitores" enquanto o Shell
/// roda (MMTaskbarEnabled); o valor de antes fica em ajustes.txt e volta ao sair
fn secondary_taskbars_off() {
    ocultar_automatico_off();
    let had = reg_dword(MM_KEY, "MMTaskbarEnabled");
    if had == Some(0) {
        return;
    }
    if shell::setting("barra_windows_monitores_antes", "").is_empty() {
        shell::set_setting("barra_windows_monitores_antes", &had.map(|v| v.to_string()).unwrap_or_else(|| "x".into()));
    }
    if set_reg_dword(MM_KEY, "MMTaskbarEnabled", 0) {
        log!("registro: MMTaskbarEnabled = 0 (antes: {:?}) - barra do Windows só no monitor principal", had);
        tell_explorer_tray();
    }
}
fn secondary_taskbars_restore() {
    ocultar_automatico_restore();
    let before = shell::setting("barra_windows_monitores_antes", "");
    if before.is_empty() {
        return;
    }
    if before == "x" {
        let (k, n) = (wz(MM_KEY), wz("MMTaskbarEnabled"));
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, pc(&k), pc(&n));
        }
    } else {
        set_reg_dword(MM_KEY, "MMTaskbarEnabled", before.parse().unwrap_or(1));
    }
    shell::set_setting("barra_windows_monitores_antes", "");
    log!("registro: MMTaskbarEnabled devolvido ({before})");
    tell_explorer_tray();
}
/// a área de trabalho de um monitor: a barra de menus em cima e o Dock na borda dele
pub fn work_area_for(hm: HMONITOR) -> RECT {
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(hm, &mut mi).as_bool() {
            return RECT::default();
        }
        let mut want = mi.rcMonitor;
        want.top += menubar::reserved_on(hm);
        if dock::on_monitor(hm) {
            let r = dock::reserved_on(hm); // PR #355: o Dock de cada monitor
            match dock::posicao() {
                1 => want.left += r,
                2 => want.right -= r,
                _ => want.bottom -= r.max(menubar::reserved_bottom(hm)),
            }
        }
        // issue #384: a borda que outro programa reservou (AppBar, como o SideDesk) continua dele
        for (hw, edge) in crate::tray::app_bars() {
            let mut r = RECT::default();
            if !IsWindowVisible(hw).as_bool() || GetWindowRect(hw, &mut r).is_err() || MonitorFromWindow(hw, MONITOR_DEFAULTTONULL) != hm {
                continue;
            }
            let m = mi.rcMonitor;
            match edge {
                0 if r.left <= m.left + 2 => want.left = want.left.max(r.right),
                2 if r.right >= m.right - 2 => want.right = want.right.min(r.left),
                1 if r.top <= m.top + 2 => want.top = want.top.max(r.bottom),
                3 if r.bottom >= m.bottom - 2 => want.bottom = want.bottom.min(r.top),
                _ => {}
            }
        }
        if want.right - want.left < 200 || want.bottom - want.top < 200 {
            want = mi.rcMonitor; // conta errada: como antes
            want.top += menubar::reserved_on(hm);
        }
        want
    }
}
pub fn apply_work_area() {
    if QUITTING.load(Ordering::Relaxed) || shell::foto() {
        return;
    }
    let mut changed = false;
    unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(hm, &mut mi).as_bool() {
            return TRUE;
        }
        let mut want = work_area_for(hm);
        let cur = mi.rcWork;
        if want == cur {
            return TRUE;
        }
        log!("área de trabalho estava {},{}-{},{}; agora {},{}-{},{}", cur.left, cur.top, cur.right, cur.bottom, want.left, want.top, want.right, want.bottom);
        // sem SPIF_SENDCHANGE: o aviso geral fazia o Explorador recalcular e desfazer
        let _ = SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(&mut want as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        *(l.0 as *mut bool) = true;
        TRUE
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut changed as *mut _ as isize));
    }
    if !changed {
        return;
    }
    // avisa só as janelas dos apps: o DefWindowProc reencaixa as maximizadas na área nova
    unsafe extern "system" fn cb2(h: HWND, _: LPARAM) -> BOOL {
        if !IsWindowVisible(h).as_bool() || apps::is_shell_window(h) {
            return TRUE;
        }
        let c = shell::class_name(h);
        if c == "Shell_TrayWnd" || c == "Shell_SecondaryTrayWnd" || mesa::is_desk_class(&c) {
            return TRUE;
        }
        if IsZoomed(h).as_bool() && !palco::estacionada(h) {
            let _ = SendMessageTimeoutW(h, WM_SETTINGCHANGE, WPARAM(SPI_SETWORKAREA.0 as usize), LPARAM(0), SMTO_ABORTIFHUNG, 200, None);
        }
        TRUE
    }
    unsafe {
        let _ = EnumWindows(Some(cb2), LPARAM(0));
    }
}
fn restore() {
    if QUITTING.swap(true, Ordering::Relaxed) {
        return;
    }
    tray::stop();
    menus::stop();
    dialogs::stop();
    janelas::stop();
    encaixe::stop();
    memoria::stop();
    barras::stop();
    sombras::stop();
    alertas::stop();
    progresso::stop();
    bloqueio::stop();
    mesa::stop(!CRASHED.load(Ordering::Relaxed) && !SESSION_ENDING.load(Ordering::Relaxed)); // sem Explorador: ele volta
    revelar::stop();
    ponteiro::stop();
    palco::stop();
    genio::stop();
    notificacoes::stop();
    show_taskbars();
    secondary_taskbars_restore();
    unsafe {
        // os outros monitores voltam inteiros
        unsafe extern "system" fn cb(hm: HMONITOR, _: HDC, _: *mut RECT, _: LPARAM) -> BOOL {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(hm, &mut mi).as_bool() && mi.dwFlags & MONITORINFOF_PRIMARY == 0 {
                let _ = SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(&mut mi.rcMonitor as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            }
            TRUE
        }
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(0));
        let mut ow = *ORIG_WORK.lock().unwrap();
        let _ = SystemParametersInfoW(SPI_SETWORKAREA, 0, Some(&mut ow as *mut _ as *mut _), SPIF_SENDCHANGE);
    }
    log!("saindo: barra do Windows e área de trabalho devolvidas");
}
/// saindo de verdade (não o reiniciar): a Captura residente e o Finder reserva fecham; as pastas voltam ao Explorador
fn sai_por_inteiro() {
    unsafe {
        let cap_msg = RegisterWindowMessageW(w!("SequoiaCaptura"));
        if let Ok(w_) = FindWindowW(w!("SequoiaCapturaMsg"), None) {
            let _ = PostMessageW(w_, cap_msg, WPARAM(0), LPARAM(0));
        }
        if let Ok(w_) = FindWindowW(w!("ArquivosJanela"), w!("\u{200B}ArquivosReserva")) {
            let _ = PostThreadMessageW(GetWindowThreadProcessId(w_, None), WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    let finder = format!("{}\\{}", shell::dir(), nomes::EXE_FINDER);
    if shell::setting("finder_padrao", "1") == "1" && std::path::Path::new(&finder).exists() {
        shell::set_setting("finder_volta", "1");
        use std::os::windows::process::CommandExt;
        if let Ok(mut c) = std::process::Command::new(&finder).args(["--padrao", "off", "--quieto"]).current_dir(shell::dir()).creation_flags(0x0800_0000).spawn() {
            let t0 = std::time::Instant::now();
            while t0.elapsed().as_millis() < 3000 && matches!(c.try_wait(), Ok(None)) {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            log!("saindo: pastas e Win+E de volta ao Explorador (o Finder volta ao abrir o WacOS)");
        }
    }
}
pub fn quit(why: &str) {
    log!("pedido para sair: {why}");
    if shell::foto() {
        return;
    }
    if why != "reiniciar" {
        sai_por_inteiro();
    }
    pastas::stop();
    limites::stop();
    bloqueio::fallback(); // saiu com a tela travada: o Windows bloqueia
    restore();
    unsafe { PostQuitMessage(0) };
}
unsafe extern "system" fn on_crash(ep: *const EXCEPTION_POINTERS) -> i32 {
    let rec = &*(*ep).ExceptionRecord;
    let at = rec.ExceptionAddress;
    let mut m = HMODULE::default();
    let _ = GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, PCWSTR(at as *const u16), &mut m);
    let mut name = [0u16; 260];
    GetModuleFileNameW(m, &mut name);
    log!("ERRO 0x{:08X} em {}+0x{:X}", rec.ExceptionCode.0, from_w(&name), at as usize - m.0 as usize);
    bloqueio::fallback();
    CRASHED.store(true, Ordering::Relaxed);
    restore(); // nunca deixar o usuário sem barra de tarefas
    EXCEPTION_CONTINUE_SEARCH
}
/// a Captura de Tela sempre aberta e escondida: a mira do Win+Shift+4 aparece na hora
fn ensure_screenshot() {
    static LAST: AtomicU32 = AtomicU32::new(0);
    unsafe {
        if QUITTING.load(Ordering::Relaxed) || !CAPTURA_EXE.load(Ordering::Relaxed) || FindWindowW(w!("SequoiaCapturaMsg"), None).is_ok() {
            return;
        }
        let now = GetTickCount();
        let l = LAST.load(Ordering::Relaxed);
        if l != 0 && now.wrapping_sub(l) < 10000 {
            return;
        }
        LAST.store(now, Ordering::Relaxed);
    }
    let exe = format!("{}\\{}", shell::dir(), nomes::EXE_SCREENSHOT);
    std::thread::spawn(move || {
        if std::process::Command::new(&exe).arg("/residente").spawn().is_ok() {
            log!("Captura de Tela residente aberta");
        }
    });
}
/// 3 tela inteira, 4 região/janela, 5 barra de ferramentas; clip = Ctrl seguro
fn screenshot(kind: i32, clip: bool) {
    unsafe {
        let m = RegisterWindowMessageW(w!("SequoiaCaptura"));
        if let Ok(w_) = FindWindowW(w!("SequoiaCapturaMsg"), None) {
            let mut pid = 0;
            GetWindowThreadProcessId(w_, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let _ = PostMessageW(w_, m, WPARAM(kind as usize), LPARAM(clip as isize));
            return;
        }
    }
    let args = format!("/{kind}{}", if clip { " /c" } else { "" });
    shell::abrir(Some("open"), &format!("{}\\{}", shell::dir(), nomes::EXE_SCREENSHOT), &args, "", SW_SHOWNORMAL);
    log!("Captura de Tela aberta agora ({args})");
}
/// o Finder reserva: um Finder já inicializado e escondido (abrir uma pasta aparece na hora)
fn ensure_reserve() {
    static LAST: AtomicU32 = AtomicU32::new(0);
    unsafe {
        if QUITTING.load(Ordering::Relaxed) || FindWindowW(w!("ArquivosJanela"), w!("\u{200B}ArquivosReserva")).is_ok() {
            return;
        }
        let now = GetTickCount();
        let l = LAST.load(Ordering::Relaxed);
        if l != 0 && now.wrapping_sub(l) < 4000 {
            return;
        }
        LAST.store(now, Ordering::Relaxed);
    }
    let exe = format!("{}\\{}", shell::dir(), nomes::EXE_FINDER);
    std::thread::spawn(move || {
        use std::os::windows::process::CommandExt;
        if std::process::Command::new(&exe).arg("--reserva").creation_flags(0x0800_0000).spawn().is_ok() {
            log!("Finder reserva preparado");
        }
    });
}
unsafe extern "system" fn warm_panels(_: HWND, _: u32, id: usize, _: u32) {
    let _ = KillTimer(None, id);
    missioncontrol::warm();
    launchpad::warm();
}
/// pré-carga: os .exe dos outros apps vão para o cache de arquivos do Windows (o primeiro clique abre rápido)
fn preload_apps() {
    unsafe { SetTimer(None, 0, 4000, Some(warm_panels)) };
    std::thread::spawn(|| {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
        let mut total = 0usize;
        for f in [nomes::EXE_SETTINGS, nomes::EXE_NOTES, nomes::EXE_CALCULATOR, nomes::EXE_TERMINAL, nomes::EXE_MONITOR] {
            if let Ok(b) = std::fs::read(format!("{}\\{f}", shell::dir())) {
                total += b.len();
            }
        }
        log!("pré-carga: {} KB dos apps no cache", total / 1024);
    });
}
/// app da frente cobrindo o monitor inteiro (vídeo, jogo, F11): Dock e barra de menus somem, como no Mac
fn is_fullscreen(mut fg: HWND) -> bool {
    unsafe {
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() || apps::is_shell_window(fg) {
            return false;
        }
        // janela filha (animação de papel de parede dentro da mesa, YASB/Lively): conta pela de topo
        let root = GetAncestor(fg, GA_ROOT);
        if !root.0.is_null() && root != fg {
            if mesa::is_desk_class(&shell::class_name(root)) {
                return false;
            }
            fg = root;
            if !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() || apps::is_shell_window(fg) {
                return false;
            }
        }
        let c = shell::class_name(fg);
        if mesa::is_desk_class(&c) || c == "Shell_TrayWnd" {
            return false;
        }
        // PR #355: janela escondida (outra Mesa) ou "ampliada" pela nossa barra não é tela cheia; conta a área de
        // conteúdo (a borda invisível de uma maximizada passa da tela), e uma maximizada só conta se o Windows não
        // deixou espaço para a nossa barra e o Dock
        let mut cloak = 0u32;
        use comum::windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
        if DwmGetWindowAttribute(fg, DWMWA_CLOAKED, &mut cloak as *mut _ as *mut _, 4).is_ok() && cloak != 0 {
            return false;
        }
        if !GetPropW(fg, w!("MacJanelaAmpliada")).0.is_null() {
            return false;
        }
        let hm = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(hm, &mut mi).as_bool() {
            return false;
        }
        let mut r = RECT::default();
        let mut o = POINT::default();
        if GetClientRect(fg, &mut r).is_err() || !ClientToScreen(fg, &mut o).as_bool() {
            return false;
        }
        r = RECT { left: r.left + o.x, top: r.top + o.y, right: r.right + o.x, bottom: r.bottom + o.y };
        let m = mi.rcMonitor;
        if !(r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom) {
            return false;
        }
        if !IsZoomed(fg).as_bool() {
            return true;
        }
        let u = work_area_for(hm);
        u.right > u.left && u.bottom > u.top && u != m
    }
}
/// jogo/vídeo em tela cheia no monitor `mon` (ou o Windows em "não incomodar"): os banners não aparecem
pub fn nao_incomodar(mon: HMONITOR) -> bool {
    if shell::foto() {
        return false;
    }
    unsafe {
        if let Ok(q) = SHQueryUserNotificationState() {
            if q == QUNS_RUNNING_D3D_FULL_SCREEN || q == QUNS_PRESENTATION_MODE || q == QUNS_BUSY {
                return true;
            }
        }
        let fg = GetForegroundWindow();
        is_fullscreen(fg) && (mon.is_invalid() || MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) == mon)
    }
}
/// com mais de um monitor, só some o que está no monitor do app em tela cheia; tela travada: tudo some
/// issue #126 (PR #177): a janela em tela cheia continua em tela cheia quando o usuário clica num app de outro
/// monitor; o monitor dela fica sem a barra (e sem o Dock, se ele estiver lá) até algo nele vir para a frente
static FS_JANELA: AtomicIsize = AtomicIsize::new(0);
fn check_fullscreen() {
    static VISTO: AtomicIsize = AtomicIsize::new(0);
    unsafe {
        let mut fg = GetForegroundWindow();
        let locked = bloqueio::active();
        let mut fs = !locked && is_fullscreen(fg);
        let fsj = HWND(FS_JANELA.load(Ordering::Relaxed) as *mut _);
        if fs {
            FS_JANELA.store(fg.0 as isize, Ordering::Relaxed);
        } else if !locked
            && !fsj.0.is_null()
            && fg != fsj
            && IsWindow(fsj).as_bool()
            && is_fullscreen(fsj)
            && (fg.0.is_null() || MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) != MonitorFromWindow(fsj, MONITOR_DEFAULTTONEAREST))
        {
            fg = fsj; // a janela da frente está em outro monitor: o app em tela cheia continua lá
            fs = true;
        } else {
            FS_JANELA.store(0, Ordering::Relaxed);
        }
        let fm = if fs { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) } else { HMONITOR::default() };
        if fs && VISTO.load(Ordering::Relaxed) != fg.0 as isize {
            log!("tela cheia: janela {:?} classe '{}' título '{}'", fg.0, shell::class_name(fg), shell::window_text(fg));
        }
        VISTO.store(if fs { fg.0 as isize } else { 0 }, Ordering::Relaxed);
        dock::set_fullscreen_mon(locked, fs, fm); // PR #355: some só o Dock do monitor da tela cheia
        menubar::set_fullscreen(locked || fs, fm, if fs { fg } else { HWND::default() });
        ilha::set_fullscreen(locked);
    }
}
unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, ev: u32, h: HWND, obj: i32, _: i32, _: u32, _: u32) {
    // maximizada por cima da barra/do Dock (issue #24)
    if ev == EVENT_OBJECT_LOCATIONCHANGE && obj == OBJID_WINDOW.0 && !h.0.is_null() && GetAncestor(h, GA_ROOT) == h {
        limites::maximizada(h);
    }
    if ev == EVENT_OBJECT_LOCATIONCHANGE && (obj != OBJID_WINDOW.0 || (h != GetForegroundWindow() && h.0 as isize != FS_JANELA.load(Ordering::Relaxed))) {
        return;
    }
    if ev == EVENT_SYSTEM_FOREGROUND {
        revelar::foreground(h);
        jogo::foreground(h);
    }
    check_fullscreen();
}
fn changed() {
    if apps::refresh() {
        dock::update();
    }
    menubar::update();
}
/// Aparência "Automático": claro das 7h às 19h, escuro no resto do dia
fn auto_appearance() {
    if shell::setting("aparencia_auto", "0") != "1" {
        return;
    }
    let st = unsafe { comum::windows::Win32::System::SystemInformation::GetLocalTime() };
    let want = (st.wHour >= 7 && st.wHour < 19) as u32;
    let key = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
    if reg_dword(key, "AppsUseLightTheme").unwrap_or(1) == want {
        return;
    }
    set_reg_dword(key, "AppsUseLightTheme", want);
    set_reg_dword(key, "SystemUsesLightTheme", want);
    log!("aparência automática: {}", if want == 1 { "clara" } else { "escura" });
    std::thread::spawn(|| unsafe {
        let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(w!("ImmersiveColorSet").0 as isize), SMTO_ABORTIFHUNG, 200, None);
    });
}
fn reg_msg(n: &str) -> u32 {
    unsafe { RegisterWindowMessageW(pc(&wz(n))) }
}
fn copydata_text(cd: &COPYDATASTRUCT, max: u32) -> Option<String> {
    if cd.lpData.is_null() || cd.cbData < 2 || cd.cbData > max {
        return None;
    }
    let s = unsafe { std::slice::from_raw_parts(cd.lpData as *const u16, cd.cbData as usize / 2) };
    Some(String::from_utf16_lossy(s).trim_end_matches('\0').to_string())
}
fn theme_now() -> i32 {
    if liquid::leopard() {
        3
    } else if liquid::golden() {
        2
    } else {
        liquid::on() as i32
    }
}
struct Ultimos {
    liquid: i32,
    theme: i32,
    all: String,
    baixo: String,
    ocultar: String,
    altura: String,
    logo: String,
    lang: i32,
}
static ULT: Global<Option<Ultimos>> = Global::new(None);
/// o Ajustes do Sistema gravou ajustes.txt
fn ajustes_mudaram() {
    crate::barraicones::icons_changed(); // PR #358: estilo dos ícones da barra de menus
    MAC_KEYS.store(!shell::so_dock() && shell::setting("atalhos_mac", "1") == "1", Ordering::Relaxed);
    WIN_H_VOZ.store(shell::setting("atalho_win_h", "ocultar") == "voz", Ordering::Relaxed);
    SELETOR_MAC.store(shell::setting("seletor_mac", "1") != "0", Ordering::Relaxed);
    SIRI_PRONTA.store(siri::pronta(), Ordering::Relaxed);
    SPOT_ATALHO.store(le_atalho_spot(), Ordering::Relaxed);
    update_keyboard_remap();
    ensure_key_thread(SWAP_LEFT_MODS.load(Ordering::Relaxed) || MAC_SPACE_KEYS.load(Ordering::Relaxed));
    let u = ULT.get().get_or_insert_with(|| Ultimos { liquid: theme_now(), theme: theme_now(), all: "?".into(), baixo: "?".into(), ocultar: "?".into(), altura: "?".into(), logo: "?".into(), lang: idioma::current() as i32 });
    shell::load_settings();
    backdrop::reload();
    anim::REDUCE_MOTION.store(shell::setting("reduzir_movimento", "0") == "1", Ordering::Relaxed);
    ilha::reload();
    {
        // efeito gênio ligado/desligado no Ajustes: vale na hora (antes só depois de reiniciar o Shell, #404 #448)
        static ULT_GENIO: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let agora = shell::setting("genio", "1");
        let mut ult = ULT_GENIO.lock().unwrap();
        if let Some(antes) = ult.as_ref() {
            if *antes != agora {
                if agora == "1" {
                    let hi: HINSTANCE = unsafe { GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default() };
                    genio::create(hi);
                } else {
                    genio::stop();
                }
                log!("gênio: {} pelo Ajustes", if agora == "1" { "ligado" } else { "desligado" });
            }
        }
        *ult = Some(agora);
    }
    {
        // issue #452: "as janelas não passam da barra de menus e do Dock" liga e desliga na hora, pelo Ajustes
        static ULT_LIMITE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let agora = shell::setting("limitar_janelas", "1");
        let mut ult = ULT_LIMITE.lock().unwrap();
        if ult.as_ref().is_some_and(|a| *a != agora) {
            if agora == "1" {
                crate::limites::start();
            } else {
                crate::limites::stop();
            }
            log!("limites: {} pelo Ajustes", if agora == "1" { "ligados" } else { "desligados" });
        }
        *ult = Some(agora);
    }
    // barra em todos os monitores, embaixo (issue #29) ou ocultando sozinha (issue #40): refaz as barras e o Dock
    let all = shell::setting("barra_todos_monitores", "1");
    let baixo = shell::setting("barra_embaixo", "0");
    let ocultar = shell::setting("barra_ocultar", "0");
    if (u.all != "?" && all != u.all) || baixo != u.baixo || (u.ocultar != "?" && ocultar != u.ocultar) {
        menubar::displays();
        dock::reload_settings();
    }
    (u.all, u.baixo, u.ocultar) = (all, baixo, ocultar);
    // altura da barra de menus (issue #68): a área de trabalho muda junto
    let altura = shell::setting("barra_altura", "padrao");
    if u.altura != "?" && altura != u.altura {
        menubar::displays();
        dock::reload_settings();
        apply_work_area();
    }
    u.altura = altura;
    // logo da barra (issue #150): maçã ou o do Windows
    let logo = shell::setting("logo_barra", "apple");
    if u.logo != "?" && logo != u.logo {
        menubar::displays();
    }
    u.logo = logo;
    let lang = idioma::from_code(&shell::setting("idioma", "en")) as i32;
    if lang != u.lang {
        u.lang = lang;
        idioma::set(lang as usize);
        apps::relabel();
        dock::icons_changed();
        log!("idioma: {}", idioma::code());
    }
    if theme_now() != u.liquid {
        // tema trocado: outro pacote de ícones
        u.liquid = theme_now();
        for a in apps::list().iter_mut() {
            a.icon.clear();
            (a.iw, a.ih, a.mac) = (0, 0, false);
        }
        dock::icons_changed();
        seletor::icons_changed();
        log!("tema mudou: ícones do Dock e do seletor recarregados");
    }
    if theme_now() != u.theme {
        // as janelas com a barra do Mac (WacOSWindow.dll) redesenham já
        u.theme = theme_now();
        unsafe extern "system" fn cb(w_: HWND, l: LPARAM) -> BOOL {
            if !GetPropW(w_, w!("MacJanela")).is_invalid() {
                let _ = PostMessageW(w_, l.0 as u32, WPARAM(0), LPARAM(0));
            }
            TRUE
        }
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(reg_msg("ShellAjustesMudaram") as isize));
        }
        log!("tema: {} (janelas avisadas)", u.theme);
        ponteiro::tema_leopard(u.theme == 3);
    }
    dock::reload_settings();
    dock::apply_theme();
    menubar::apply_theme();
    menubar::update();
    apply_work_area();
    mesa::settings_changed();
    widgets::settings_changed();
    jogo::reload();
    palco::sync();
    if !shell::so_dock() && !jogo::ativo() {
        revelar::start();
    }
}
unsafe extern "system" fn msg_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    if m == shell::WM_NA_INTERFACE {
        shell::roda_na_interface(l);
        return LRESULT(0);
    }
    if let Some(r) = menus::vidro_msg(m, w_, l) {
        return r; // menu de contexto de um app nosso pedindo o vidro
    }
    if m == WM_SETTINGCHANGE && w_.0 == SPI_SETWORKAREA.0 as usize && !QUITTING.load(Ordering::Relaxed) {
        // outro programa devolveu a área de trabalho para a tela inteira: reaplica a nossa NA HORA (issue #1), no
        // máximo 8 por segundo; a briga (3 ou mais em 1 s) desliga o ocultar automático da barra do Windows (issue #62)
        static WIN: AtomicU32 = AtomicU32::new(0);
        static N: AtomicI32 = AtomicI32::new(0);
        let now = GetTickCount();
        if now.wrapping_sub(WIN.load(Ordering::Relaxed)) > 1000 {
            WIN.store(now, Ordering::Relaxed);
            N.store(0, Ordering::Relaxed);
        }
        let n = N.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 8 {
            apply_work_area();
        }
        if n == 3 {
            ocultar_automatico_off();
        }
    }
    let reload = reg_msg("ShellAjustesMudaram");
    if m == reg_msg("ShellReiniciar") {
        // o Shell novo abre já (depois de compilar, é a versão nova) e espera este sair
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        match std::process::Command::new(&exe).arg("--depois-de").arg(GetCurrentProcessId().to_string()).current_dir(shell::dir()).spawn() {
            Ok(_) => {}
            Err(e) => log!("reiniciar: não abriu o Shell novo ({e})"),
        }
        mesa::no_explorer_on_exit();
        tray::sem_aviso_ao_sair();
        janelas::manter_ao_reiniciar();
        quit("reiniciar");
        return LRESULT(0);
    }
    if m == reg_msg("ShellAbrirCentral") {
        central::toggle();
        return LRESULT(0);
    }
    if m == reg_msg("ShellAbrirNotificacoes") {
        notificacoes::toggle();
        return LRESULT(0);
    }
    if m == reg_msg("ShellAbrirSpotlight") {
        post(WM_APP_SPOTLIGHT, 0, 0);
        return LRESULT(0);
    }
    if m == reg_msg("ShellAbrirPainel") {
        // pedido de fora: entra na fila de entrada da janela da frente enquanto abre (senão não vem para a frente)
        let fg = GetForegroundWindow();
        let ft = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let me = GetCurrentThreadId();
        let att = ft != 0 && ft != me && AttachThreadInput(me, ft, true).as_bool();
        match w_.0 {
            1 => launchpad::toggle(),
            2 => missioncontrol::toggle(),
            3..=6 => spotlight::open_mode(w_.0 as i32 - 2),
            7 => spotlight::toggle(),
            8 => sobre::show(),
            9 => central::toggle(),
            10 => notificacoes::toggle(),
            12 => dock::open_apps_stack(),
            13 => seletor::step(1),
            14 => seletor::key(VK_ESCAPE.0 as u32),
            15 => dock::open_downloads_stack(),
            16 => dashboard::toggle(),
            17 => espacos::toggle(),
            18 => tempo::enter(),
            19 => crate::novidades::show(), // Ajustes > Geral > Novidades desta versão
            _ => {}
        }
        if att {
            let _ = AttachThreadInput(me, ft, false);
        }
        return LRESULT(0);
    }
    if atualizacao::handle(m) {
        return LRESULT(0);
    }
    if m == reg_msg("ShellReiniciarVidro") {
        backdrop::restart();
        return LRESULT(1);
    }
    if m == reg_msg("ShellCapturaVisivel") {
        backdrop::capture_visible(w_.0 != 0);
        return LRESULT(1);
    }
    if m == reg_msg("ShellCapturaFeita") {
        ilha::captura(w_.0 != 0);
        return LRESULT(0);
    }
    if m == reg_msg("ShellJanelaAbrir") {
        // WacOSWindow.dll: janela nova, escondida e pintada
        abrir::open(HWND(w_.0 as *mut _), HWND(l.0 as *mut _));
        return LRESULT(0);
    }
    if m == reg_msg("ShellAmpliarFoto") {
        // WacOSWindow.dll: a janela já mudou de tamanho
        crate::ampliar::second_photo(HWND(w_.0 as *mut _));
        return LRESULT(0);
    }
    if m == reg_msg("ShellAmpliarPronto") {
        // a janela já reapareceu
        crate::ampliar::shown(HWND(w_.0 as *mut _));
        return LRESULT(0);
    }
    if m == reg_msg("ShellMenuVerde") {
        // ponteiro parado no botão verde (DLL ou app nosso)
        crate::verde::show(HWND(w_.0 as *mut _), POINT { x: (l.0 & 0xFFFF) as i16 as i32, y: ((l.0 >> 16) & 0xFFFF) as i16 as i32 });
        return LRESULT(0);
    }
    if m == reg_msg("ShellJanelaFechar") {
        // WacOSWindow.dll: a janela vai sumir agora
        return LRESULT(crate::ampliar::fechar(HWND(w_.0 as *mut _), l.0) as isize);
    }
    if m == reg_msg("ShellDockPastas") {
        // o Finder fixou pastas no Dock (issue #469): relê o dock-pastas.txt
        dock::reload_settings();
        log!("dock: pastas fixadas pelo Finder");
        return LRESULT(0);
    }
    if m == reg_msg("ShellIconeMudou") {
        apps::reload_icons();
        crate::barraicones::icons_changed();
        log!("ícone próprio: Dock, Alt+Tab, Launchpad e barra de menus recarregados");
        return LRESULT(0);
    }
    if m == WM_COPYDATA && l.0 != 0 {
        let cd = &*(l.0 as *const COPYDATASTRUCT);
        match cd.dwData {
            0x4C50_4150 => {
                // 'PAPL': o Ajustes escolheu o papel de parede
                return match copydata_text(cd, 4096) {
                    Some(p) => {
                        mesa::wallpaper_now(&p);
                        LRESULT(1)
                    }
                    None => LRESULT(0),
                };
            }
            0x514C_4F4B => {
                // 'QLOK': Quick Look pedido pelo Finder (vazio = fechar); responde já e abre logo depois
                let p = copydata_text(cd, 8192).unwrap_or_default();
                post(WM_APP + 77, 0, Box::into_raw(Box::new(p)) as isize);
                return LRESULT(1);
            }
            0x4952_4953 | 0x5452_4953 | 0x4152_4953 | 0x4C49_5242 => {
                // 'SIRI'/'SIRT' pergunta, 'SIRA' abre o campo, 'BRIL' mostra o brilho n na Ilha
                let Some(t) = copydata_text(cd, 16384) else { return LRESULT(0) };
                match cd.dwData {
                    0x4C49_5242 => ilha::brilho(t.trim().parse().unwrap_or(0)),
                    0x4152_4953 => post(WM_APP + 79, 0, 0),
                    _ => post(WM_APP + 78, (cd.dwData == 0x5452_4953) as usize, Box::into_raw(Box::new(t)) as isize),
                }
                return LRESULT(1);
            }
            0x4149_4C49 => {
                // 'ILIA': uma frase para a IA da Ilha como se tivesse sido falada (scripts e testes sem microfone)
                let Some(t) = copydata_text(cd, 16384) else { return LRESULT(0) };
                ilha::assistente_texto(&t);
                return LRESULT(1);
            }
            0x534A_5354 => {
                // 'SJST': o Ajustes manda "chave=valor" (ele pode estar num contêiner com outro %APPDATA%)
                if let Some(kv) = copydata_text(cd, 65536) {
                    if let Some((k, v)) = kv.split_once('=') {
                        if !k.is_empty() && k.len() < 128 && !kv.contains('\n') {
                            shell::set_setting(k, v);
                            let _ = PostMessageW(h, reload, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                return LRESULT(1);
            }
            0x414D_504C => {
                // 'AMPL': WacOSWindow.dll pede o ampliar animado
                #[repr(C)]
                struct Msg {
                    hwnd: u64,
                    from: RECT,
                    to: RECT,
                    flags: i32,
                    cap: u32,
                }
                if cd.cbData as usize != std::mem::size_of::<Msg>() || cd.lpData.is_null() {
                    return LRESULT(0);
                }
                let mm = &*(cd.lpData as *const Msg);
                return LRESULT(crate::ampliar::start(HWND(mm.hwnd as usize as *mut _), mm.from, mm.to, mm.flags, mm.cap) as isize);
            }
            _ => {
                return LRESULT(0);
            }
        }
    }
    if m == WM_APP + 79 {
        siri::abrir(true);
        return LRESULT(0);
    }
    if m == WM_APP + 78 && l.0 != 0 {
        let q = Box::from_raw(l.0 as *mut String);
        siri::perguntar_com(&q, w_.0 != 0);
        return LRESULT(0);
    }
    if m == WM_APP + 77 && l.0 != 0 {
        let p = Box::from_raw(l.0 as *mut String);
        if p.is_empty() {
            quicklook::close();
        } else {
            quicklook::toggle(&p);
        }
        return LRESULT(0);
    }
    if m == reload {
        ajustes_mudaram();
        return LRESULT(0);
    }
    let shk = WM_SHELLHOOK.load(Ordering::Relaxed);
    if shk != 0 && m == shk {
        match w_.0 as u32 & 0x7FFF {
            HSHELL_WINDOWCREATED | HSHELL_WINDOWDESTROYED | HSHELL_WINDOWACTIVATED | HSHELL_REDRAW => {
                changed();
                if w_.0 as u32 & 0x7FFF == HSHELL_REDRAW && w_.0 & 0x8000 != 0 {
                    // HSHELL_FLASH: app pedindo atenção
                    apps::refresh();
                    // issue #361: o pulo segue "Pular quando chega uma notificação" (pulo_notificacao) e vale uma vez por
                    // pedido. O app que pisca repete o HSHELL_FLASH até ir para a frente; cada um recomeçava o pulo, e
                    // enquanto pula a faixa inteira do Dock fica com o mouse
                    if let Some(a) = apps::of_window(HWND(l.0 as *mut _)) {
                        let agora = GetTickCount();
                        if shell::setting("pulo_notificacao", "1") == "1" && (a.attention_at == 0 || agora.wrapping_sub(a.attention_at) > 30000) {
                            a.attention_at = agora;
                            dock::update();
                        }
                    }
                }
            }
            HSHELL_GETMINRECT => {
                // para onde a janela encolhe ao minimizar: o Dock
                let shi = l.0 as *mut SHELLHOOKINFO;
                if !shi.is_null() {
                    let mut r = RECT::default();
                    if genio::on_min_rect((*shi).hwnd, &mut r) {
                        (*shi).rc = r;
                        return LRESULT(1);
                    }
                    r = dock::minimize_target((*shi).hwnd);
                    if r.right > r.left {
                        (*shi).rc = r;
                        SetTimer(msg(), 7, 450, None);
                        return LRESULT(1);
                    }
                }
            }
            _ => {}
        }
        return LRESULT(0);
    }
    match m {
        WM_TIMER => {
            match w_.0 {
                7 => {
                    let _ = KillTimer(msg(), 7);
                    changed();
                }
                1 => {
                    {
                        // issue #335: a Economia de energia liga e desliga sem aviso nos ajustes: o vidro é refeito
                        static SEM_T: AtomicI32 = AtomicI32::new(-1);
                        let st_ = crate::backdrop::sem_transparencia() as i32;
                        let antes = SEM_T.swap(st_, Ordering::Relaxed);
                        if antes >= 0 && antes != st_ {
                            crate::backdrop::reload();
                        }
                    }
                    if STOP_OTHER_MAPS.load(Ordering::Relaxed) && (SWAP_LEFT_MODS.load(Ordering::Relaxed) || MAC_SPACE_KEYS.load(Ordering::Relaxed)) {
                        update_keyboard_remap();
                    }
                    static TICKS: AtomicU32 = AtomicU32::new(0);
                    if TICKS.fetch_add(1, Ordering::Relaxed) % 60 == 0 {
                        auto_appearance();
                    }
                    changed();
                    check_fullscreen();
                    hide_taskbars();
                    apply_work_area();
                    if shell::setting("finder_reserva", "1") == "1" {
                        ensure_reserve();
                    }
                    ensure_screenshot();
                }
                2 => tray::keepalive(),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_HOTKEY => {
            quit("atalho Ctrl+Alt+Shift+F12");
            return LRESULT(0);
        }
        WM_APP_SETTINGS => {
            shell::open_settings("");
            return LRESULT(0);
        }
        WM_APP_SNAP => {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return LRESULT(0);
            }
            if w_.0 == VK_LEFT.0 as usize || w_.0 == VK_RIGHT.0 as usize {
                let root = GetAncestor(fg, GA_ROOT);
                if !root.0.is_null() && !apps::is_shell_window(root) && GetWindowLongW(root, GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0 {
                    encaixe::half(root, w_.0 == VK_RIGHT.0 as usize);
                }
                return LRESULT(0);
            }
            // o "ampliar" do Mac (MacJanela.dll): ocupa a área de trabalho e mantém cantos e sombra
            let zoom = reg_msg("MacJanelaAmpliar");
            let ampliada = !GetPropW(fg, w!("MacJanelaAmpliada")).is_invalid();
            if w_.0 == VK_UP.0 as usize {
                if !ampliada {
                    let _ = PostMessageW(fg, zoom, WPARAM(0), LPARAM(0));
                }
            } else if ampliada {
                let _ = PostMessageW(fg, zoom, WPARAM(0), LPARAM(0));
            } else {
                let _ = ShowWindowAsync(fg, SW_MINIMIZE);
            }
            return LRESULT(0);
        }
        WM_APP_MISSION => {
            if launchpad::is_open() {
                launchpad::toggle();
            }
            shell::libera_frente();
            missioncontrol::toggle();
            return LRESULT(0);
        }
        WM_APP_EXPOSE => {
            let fg = GetForegroundWindow();
            let root = if fg.0.is_null() { HWND::default() } else { GetAncestor(fg, GA_ROOTOWNER) };
            apps::refresh();
            let a = if !root.0.is_null() && !apps::is_shell_window(root) { apps::of_window(root) } else { None };
            match a {
                Some(a) => {
                    let (id, name) = (apps::expose_id_of(&a.id, &a.exe), a.name.clone());
                    if launchpad::is_open() {
                        launchpad::toggle();
                    }
                    shell::libera_frente();
                    missioncontrol::toggle_app(&id, &name);
                }
                None => log!("Exposé do app: a janela da frente não é de um app do Dock"),
            }
            return LRESULT(0);
        }
        WM_APP_MACKEY => {
            let fg = GetForegroundWindow();
            let root = if fg.0.is_null() { HWND::default() } else { GetAncestor(fg, GA_ROOT) };
            if root.0.is_null() || apps::is_shell_window(root) || apps::is_shell_window(GetAncestor(root, GA_ROOTOWNER)) {
                return LRESULT(0);
            }
            if w_.0 == 'W' as usize {
                log!("atalho Win+W: fechando a janela {:?}", root.0);
                let _ = PostMessageW(root, WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
                return LRESULT(0);
            }
            apps::refresh();
            let a = apps::of_window(GetAncestor(root, GA_ROOTOWNER)).or_else(|| apps::of_window(root));
            let Some(a) = a else {
                log!("atalho Win+{}: janela da frente sem app no Dock", w_.0 as u8 as char);
                return LRESULT(0);
            };
            if w_.0 == 'Q' as usize {
                if a.finder {
                    return LRESULT(0); // como no Mac: o Finder não se encerra
                }
                log!("atalho Win+Q: encerrando {}", a.name);
                apps::quit(a);
            } else {
                log!("atalho Win+H: ocultando {}", a.name);
                apps::hide(a);
            }
            dock::update();
            return LRESULT(0);
        }
        WM_APP_LOCK => {
            bloqueio::lock();
            return LRESULT(0);
        }
        WM_APP_MONITOR => {
            crate::apps::espera_abrir(); // a tecla foi engolida pelo gancho: o app aberto não ganhava a frente (issue #268)
            if w_.0 == 1 {
                shell::open_force_quit(false);
            } else {
                shell::open_monitor();
            }
            return LRESULT(0);
        }
        WM_APP_SWITCH => {
            seletor::step(w_.0 as isize as i32);
            return LRESULT(0);
        }
        WM_APP_SWITCH_KEY => {
            seletor::key(w_.0 as u32);
            return LRESULT(0);
        }
        WM_APP_SWITCH_END => {
            seletor::release();
            return LRESULT(0);
        }
        WM_APP_SIRI => {
            if launchpad::is_open() {
                launchpad::toggle();
            }
            if spotlight::is_open() {
                spotlight::toggle();
            }
            shell::libera_frente();
            siri::abrir(false);
            return LRESULT(0);
        }
        WM_APP_SPOTLIGHT => {
            if launchpad::is_open() {
                launchpad::toggle();
            }
            shell::libera_frente();
            spotlight::toggle();
            return LRESULT(0);
        }
        WM_APP_LAUNCHPAD => {
            shell::libera_frente();
            launchpad::toggle();
            return LRESULT(0);
        }
        WM_APP_WINKEY => {
            mesa::win_key(w_.0 as u16);
            return LRESULT(0);
        }
        WM_APP_CAPTURA => {
            screenshot(w_.0 as i32, l.0 != 0);
            return LRESULT(0);
        }
        WM_APP_VOLUME => {
            let vk = w_.0 as u32;
            if vk == VK_F14.0 as u32 || vk == VK_F15.0 as u32 {
                central::brilho_passo(if vk == VK_F15.0 as u32 { 1 } else { -1 }); // brilho (issue #38)
            } else if [VK_MEDIA_PLAY_PAUSE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP].iter().any(|v| v.0 as u32 == vk) {
                let c = if vk == VK_MEDIA_NEXT_TRACK.0 as u32 {
                    1
                } else if vk == VK_MEDIA_PREV_TRACK.0 as u32 {
                    2
                } else if vk == VK_MEDIA_STOP.0 as u32 {
                    3
                } else {
                    0
                };
                atalhos::media_command("", "", c); // issue #37
            } else {
                som::key(vk, l.0 != 0);
            }
            return LRESULT(0);
        }
        WM_SYSCOMMAND if w_.0 & 0xFFF0 == SC_TASKLIST as usize => {
            // Ctrl+Esc com o Shell como Taskman (sem Explorador): Launchpad
            shell::libera_frente();
            launchpad::toggle();
            return LRESULT(0);
        }
        WM_QUERYENDSESSION => return LRESULT(1),
        WM_ENDSESSION => {
            if w_.0 != 0 {
                log!("fim da sessão do Windows");
                SESSION_ENDING.store(true, Ordering::Relaxed);
                restore();
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(h, m, w_, l)
}
/// o Shell de verdade: janelas, ganchos, barra do Windows escondida e o laço de mensagens. Nunca roda no modo foto.
pub fn rodar(args: &[String]) -> i32 {
    if migrar::trocar_pelo_novo() {
        return 0;
    }
    unsafe {
        if let Some(i) = args.iter().position(|a| a == "--depois-de") {
            // reinício: espera o Shell antigo sair (até 20 s)
            if let Some(pid) = args.get(i + 1).and_then(|p| p.parse().ok()) {
                if let Ok(old) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                    WaitForSingleObject(old, 20000);
                    let _ = CloseHandle(old);
                }
            }
        }
        if bloqueio::watchdog(args) || mesa::watchdog(args) {
            return 0;
        }
        let single = CreateMutexW(None, true, w!("ShellProprioUmaInstancia")).unwrap_or_default();
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // reinício: o Shell antigo ainda não largou: espera ele sair (até 60 s)
            let r = if args.iter().any(|a| a == "--depois-de") { WaitForSingleObject(single, 60000) } else { WAIT_TIMEOUT };
            if r != WAIT_OBJECT_0 && r != WAIT_ABANDONED {
                return 0;
            }
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hi: HINSTANCE = GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default();
        shell::set_inst(hi);
        let dir = shell::dir();
        // o log da sessão anterior fica em shell-anterior.log
        let _ = std::fs::rename(format!("{dir}\\shell.log"), format!("{dir}\\shell-anterior.log"));
        shell::log_abrir(&format!("{dir}\\shell.log"));
        log!("Shell iniciando (porte em Rust)");
        let _ = OleInitialize(None);
        if !ui::init() {
            log!("erro: Direct2D/DirectWrite");
            return 1;
        }
        shell::load_settings();
        backdrop::reload();
        anim::REDUCE_MOTION.store(shell::setting("reduzir_movimento", "0") == "1", Ordering::Relaxed);
        migrar::registro();
        if shell::setting("finder_volta", "") == "1" {
            // voltando depois de "Desligar o WacOS": as pastas e o Win+E voltam ao Finder (issue #1)
            shell::set_setting("finder_volta", "");
            let finder = format!("{dir}\\{}", nomes::EXE_FINDER);
            if std::path::Path::new(&finder).exists() {
                shell::set_setting("finder_padrao", "1");
                shell::abrir(Some("open"), &finder, "--quieto --padrao on", "", SW_HIDE);
                log!("finder: de volta depois do Desligar (finder_padrao=1, --padrao on)");
            }
        }
        boot::show(hi);
        SetUnhandledExceptionFilter(Some(on_crash));
        let mut ow = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut ow as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        *ORIG_WORK.lock().unwrap() = ow;
        apps::load(&format!("{dir}\\{}", nomes::EXE_FINDER));
        apps::refresh();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(msg_proc), hInstance: hi, lpszClassName: w!("ShellMensagens"), ..Default::default() });
        let g_msg = CreateWindowExW(WS_EX_TOOLWINDOW, w!("ShellMensagens"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, hi, None).unwrap_or_default();
        MSG_WND.store(g_msg.0 as isize, Ordering::Relaxed);
        shell::set_msg_wnd(g_msg);
        apps::ours().push(g_msg);
        let _ = ChangeWindowMessageFilterEx(g_msg, RegisterWindowMessageW(w!("WacOSMenuVidro")), MSGFLT_ALLOW, None);
        atualizacao::start(g_msg);
        boot::progress(0.2);
        let ok = menubar::create(hi) && dock::create(hi) && launchpad::create(hi) && missioncontrol::create(hi) && central::create(hi) && spotlight::create(hi) && alertas::create(hi) && sobre::create(hi) && seletor::create(hi) && som::create(hi);
        if !ok {
            log!("erro criando as janelas");
            restore();
            return 1;
        }
        if !crate::novidades::create(hi) {
            log!("novidades: janela não criada");
        }
        // "Só Dock e barra de menus": o que não é a barra nem o Dock fica de fora
        let so_dock = shell::so_dock();
        if so_dock {
            log!("modo: só Dock e barra de menus");
        }
        instalados::start();
        indice::start();
        if !so_dock {
            revelar::start();
            ponteiro::start();
        }
        ponteiro::tema_leopard(liquid::leopard());
        genio::create(hi);
        palco::recupera();
        if !so_dock {
            palco::sync();
            widgets::create(hi);
        }
        notificacoes::create(hi);
        ilha::create(hi);
        if !so_dock {
            notarapida::create(hi);
            progresso::create(hi);
            cantos::start();
        }
        jogo::start();
        leve::start();
        brilho::start();
        boot::progress(0.7);
        tray::start(Box::new(menubar::update));
        mesa::start(hi, g_msg);
        menus::start();
        if !so_dock {
            dialogs::start();
            janelas::start();
            encaixe::start();
            memoria::start();
            pastas::start();
        }
        limites::start();
        if !so_dock {
            sombras::start();
        }
        hide_taskbars();
        SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(on_barra_windows), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        secondary_taskbars_off();
        apply_work_area();
        WM_SHELLHOOK.store(RegisterWindowMessageW(w!("SHELLHOOK")), Ordering::Relaxed);
        let _ = RegisterShellHookWindow(g_msg);
        let _ = RegisterHotKey(g_msg, 1, MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, VK_F12.0 as u32);
        // só Dock: a tecla Windows, o Alt+Tab e a captura de tela ficam com o Windows
        FULL_HOOK.store(!so_dock && shell::setting("tecla_windows_launchpad", "1") == "1", Ordering::Relaxed);
        ALT_TAB_SEMPRE.store(!so_dock, Ordering::Relaxed);
        SIRI_PRONTA.store(siri::pronta(), Ordering::Relaxed);
        MAC_KEYS.store(!so_dock && shell::setting("atalhos_mac", "1") == "1", Ordering::Relaxed);
        WIN_H_VOZ.store(shell::setting("atalho_win_h", "ocultar") == "voz", Ordering::Relaxed);
    SELETOR_MAC.store(shell::setting("seletor_mac", "1") != "0", Ordering::Relaxed);
        SPOT_ATALHO.store(le_atalho_spot(), Ordering::Relaxed);
        update_keyboard_remap();
        CAPTURA_EXE.store(!so_dock && std::path::Path::new(&format!("{dir}\\{}", nomes::EXE_SCREENSHOT)).exists(), Ordering::Relaxed);
        if !so_dock {
            ensure_screenshot();
        }
        VOLUME_KEYS.store(shell::setting("volume_mac", "1") == "1", Ordering::Relaxed);
        ensure_key_thread(FULL_HOOK.load(Ordering::Relaxed) || VOLUME_KEYS.load(Ordering::Relaxed) || SWAP_LEFT_MODS.load(Ordering::Relaxed) || MAC_SPACE_KEYS.load(Ordering::Relaxed) || (!so_dock && shell::setting("bloqueio", "1") != "0"));
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_win_event), 0, 0, WINEVENT_OUTOFCONTEXT);
        jogo::gancho_posicao(on_win_event, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        SetTimer(g_msg, 1, 1000, None);
        SetTimer(g_msg, 2, 200, None);
        log!("pronto: {} apps no Dock", apps::list().len());
        // BETA-TEST (WacOSTroca --iniciar): o aviso de "subiu bem"; sem ele em 90 s o vigia volta para o C++
        if !shell::foto() {
            let _ = std::fs::write(std::path::PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Shell").join("beta-ok.txt"), std::process::id().to_string());
        }
        boot::done();
        crate::novidades::ao_iniciar(); // uma vez por versão, alguns segundos depois de subir
        mesa::run_startup_apps();
        preload_apps();
        sentinela::start(g_msg);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            mesa::pulse(); // o vigia vê o pulso também com a fila sempre cheia
            sentinela::ULTIMA_MSG.store(m.message, Ordering::Relaxed);
            sentinela::ULTIMA_JANELA.store(m.hwnd.0 as isize, Ordering::Relaxed);
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        restore();
        let _ = DeregisterShellHookWindow(g_msg);
        // sai direto, com tudo já devolvido ao Windows (as threads de fundo ainda rodando escreviam no log fechado)
        shell::log_descarrega();
        let _ = ReleaseMutex(single);
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    0
}
