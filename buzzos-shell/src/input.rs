use crate::{
    grab_resize::ResizeEdge,
    shell::{spawn, titlebar_hit, Action, EDGE, TITLE_H},
    state::{wdata, Backend, Buzz},
};
use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Device as _, Event, InputBackend, InputEvent, KeyState, KeyboardKeyEvent,
        PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    desktop::Window,
    input::{
        keyboard::{keysyms as ks, FilterResult},
        pointer::{AxisFrame, ButtonEvent, GrabStartData, MotionEvent},
    },
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
};
use std::time::{Duration, Instant};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

enum Key { Clips, Del, Lock, Project, Screen(i32), Quick, Calendar, Task(usize), Snap(bool), MinAll, Menu, CycleBack, Snip(u8), Rec(bool), Spawn(&'static str), Vol(i8), Desktop, Launcher, Char(char), Back, Enter, Esc, Terminal, Close, Max, Min, Cycle, Quit, Vt(i32), Nav(i32), Nothing }

pub enum Frame { Title(u8), Edge(ResizeEdge), Inside }

/// Puntero que corresponde a un borde
pub fn edge_cursor(e: ResizeEdge) -> &'static str {
    match (e.intersects(ResizeEdge::LEFT), e.intersects(ResizeEdge::RIGHT), e.intersects(ResizeEdge::TOP), e.intersects(ResizeEdge::BOTTOM)) {
        (true, _, true, _) | (_, true, _, true) => "nwse",
        (true, _, _, true) | (_, true, true, _) => "nesw",
        (true, ..) | (_, true, ..) => "ew",
        _ => "ns",
    }
}

impl Buzz {
    /// Rueda en «Todas las aplicaciones» del menú Inicio (v = pasos)
    pub fn scroll_start(&mut self, v: f64) {
        if !self.shell.all_apps { return; }
        let max = self.shell.all_rows().saturating_sub(6);
        let n = (self.shell.scroll as f64 + v * 3.0).round().clamp(0.0, max as f64) as usize;
        if n != self.shell.scroll { self.shell.scroll = n; self.shell.dirty = true; }
    }

    /// Modo TV: un ratón se ha movido, así que desde ahora se ve el puntero
    fn mouse_seen(&mut self, d: &impl smithay::backend::input::Device) {
        if self.shell.mice.insert(d.id()) { tracing::info!("ratón en uso: {} ({})", d.id(), d.name()); }
    }

    pub fn process_input<I: InputBackend>(&mut self, event: InputEvent<I>) {
        // cualquier uso del teclado o el ratón enciende la pantalla y reinicia la cuenta de inactividad
        self.last_input = Instant::now();
        self.slept = false;
        if self.shell.blank { self.shell.blank = false; self.shell.dirty = true; }
        match event {
            InputEvent::DeviceRemoved { device } => if self.shell.mice.remove(&device.id()) { tracing::info!("ratón desconectado: {}", device.id()); self.shell.dirty = true; },
            InputEvent::Keyboard { event } => self.on_key(event.key_code(), event.state(), event.time_msec()),
            InputEvent::PointerMotion { event } => {
                if self.shell.tv { self.mouse_seen(&event.device()); }
                // los juegos leen el movimiento en sí, aunque el puntero no se mueva
                let ptr = self.seat.get_pointer().unwrap();
                let under = if self.shell.greeter.is_some() || self.shell.snip.is_some() { None } else { self.surface_under(self.pointer_location) };
                ptr.relative_motion(self, under.clone(), &smithay::input::pointer::RelativeMotionEvent { delta: event.delta(), delta_unaccel: event.delta_unaccel(), utime: event.time() });
                let mut to = self.pointer_location + event.delta();
                if let Some((s, at)) = under {
                    use smithay::wayland::pointer_constraints::{with_pointer_constraint, PointerConstraint};
                    let mut hold = false; let here = (self.pointer_location - at).to_i32_round::<i32>(); let next = (to - at).to_i32_round::<i32>();
                    with_pointer_constraint(&s, &ptr, |c| if let Some(c) = c.filter(|c| c.is_active() && c.region().is_none_or(|r| r.contains(here))) {
                        hold = match &*c { PointerConstraint::Locked(_) => true, PointerConstraint::Confined(c) => c.region().is_some_and(|r| !r.contains(next)) };
                    });
                    let confined = with_pointer_constraint(&s, &ptr, |c| c.is_some_and(|c| c.is_active()));
                    if hold || (confined && self.surface_under(to).map(|u| u.0) != Some(s)) { ptr.frame(self); to = self.pointer_location; if hold { return; } }
                }
                let p = crate::screens::clamp(&self.rects(), self.pointer_location, to);
                self.on_motion(p, event.time_msec());
            }
            InputEvent::PointerMotionAbsolute { event } => {
                if self.shell.tv { self.mouse_seen(&event.device()); }
                let (w, h) = self.output_size();
                let p = event.position_transformed((w, h).into());
                self.on_motion(p, event.time_msec());
            }
            InputEvent::PointerButton { event } => self.on_button(event.button_code(), event.state(), event.time_msec()),
            InputEvent::PointerAxis { event } => {
                if self.shell.greeter.is_some() { return; }
                if self.shell.launcher {
                    // rueda en «Todas las aplicaciones»
                    self.scroll_start(event.amount_v120(Axis::Vertical).map(|d| d / 120.0).or_else(|| event.amount(Axis::Vertical).map(|d| d / 15.0)).unwrap_or(0.0));
                    return;
                }
                if self.shell.clips.open { let v = event.amount_v120(Axis::Vertical).or_else(|| event.amount(Axis::Vertical)).unwrap_or(0.0); let c = &mut self.shell.clips; c.scroll = (c.scroll as i32 + if v > 0.0 { 1 } else if v < 0.0 { -1 } else { 0 }).clamp(0, (c.list.len() as i32 - 1).max(0)) as usize; self.shell.dirty = true; return; }
                if self.shell.calendar && self.shell.notes_rect().to_f64().contains(self.pointer_location) {
                    let v = event.amount_v120(Axis::Vertical).or_else(|| event.amount(Axis::Vertical)).unwrap_or(0.0);
                    let n = self.shell.note_scroll as i32 + if v > 0.0 { 1 } else if v < 0.0 { -1 } else { 0 };
                    self.shell.note_scroll = n.clamp(0, (crate::notify::all().len() as i32 - 1).max(0)) as usize; self.shell.dirty = true;
                    return;
                }
                // rueda sobre la bandeja o el volumen: sube y baja
                if matches!(self.shell.hit(self.pointer_location), Some(Action::Quick | Action::VolBar | Action::VolMute)) {
                    let v = event.amount_v120(Axis::Vertical).map(|d| d / 120.0).or_else(|| event.amount(Axis::Vertical).map(|d| d / 15.0)).unwrap_or(0.0);
                    if v != 0.0 { crate::volume::send(crate::volume::Cmd::Step(if v < 0.0 { 2 } else { -2 })); self.shell.dirty = true; }
                    return;
                }
                let source = event.source();
                let h = event.amount(Axis::Horizontal).unwrap_or_else(|| event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.);
                let v = event.amount(Axis::Vertical).unwrap_or_else(|| event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.);
                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                if h != 0.0 { frame = frame.value(Axis::Horizontal, h); if let Some(d) = event.amount_v120(Axis::Horizontal) { frame = frame.v120(Axis::Horizontal, d as i32); } }
                if v != 0.0 { frame = frame.value(Axis::Vertical, v); if let Some(d) = event.amount_v120(Axis::Vertical) { frame = frame.v120(Axis::Vertical, d as i32); } }
                if source == AxisSource::Finger {
                    if event.amount(Axis::Horizontal) == Some(0.0) { frame = frame.stop(Axis::Horizontal); }
                    if event.amount(Axis::Vertical) == Some(0.0) { frame = frame.stop(Axis::Vertical); }
                }
                let ptr = self.seat.get_pointer().unwrap();
                ptr.axis(self, frame);
                ptr.frame(self);
            }
            _ => {}
        }
    }

    pub fn on_key(&mut self, code: smithay::backend::input::Keycode, state: KeyState, time: u32) {
        // modo TV: los mandos (Bluetooth, USB o HDMI) envían códigos propios que las apps no entienden
        let mut code = code;
        if self.shell.tv {
            let k = code.raw().saturating_sub(8);
            if matches!(tv_remote(k), 102 | 63..=68) && state == KeyState::Pressed { self.tv_home(); }
            code = (tv_remote(k) + 8).into();
        }
        let serial = SERIAL_COUNTER.next_serial();
        let kb = self.seat.get_keyboard().unwrap();
        let key = kb.input::<Key, _>(self, code, state, serial, time, |st, m, h| {
            let sym = h.modified_sym().raw();
            let pressed = state == KeyState::Pressed;
            // pantalla de bienvenida: el teclado es todo suyo (salvo cambiar de consola)
            if st.shell.greeter.is_some() {
                if code.raw() == 133 || code.raw() == 134 { st.win_down = pressed; st.super_alone = false; }
                if !pressed { return FilterResult::Intercept(Key::Nothing); }
                if m.ctrl && m.alt && (ks::KEY_XF86Switch_VT_1..=ks::KEY_XF86Switch_VT_12).contains(&sym) {
                    return FilterResult::Intercept(Key::Vt((sym - ks::KEY_XF86Switch_VT_1 + 1) as i32));
                }
                return FilterResult::Intercept(match sym {
                    ks::KEY_Escape => Key::Esc,
                    ks::KEY_Return | ks::KEY_KP_Enter => Key::Enter,
                    ks::KEY_BackSpace => Key::Back,
                    ks::KEY_Up | ks::KEY_ISO_Left_Tab => Key::Nav(-1),
                    ks::KEY_Down | ks::KEY_Tab => Key::Nav(1),
                    // los atajos no escriben en la contraseña
                    _ if m.ctrl || m.alt || m.logo || st.win_down => Key::Nothing,
                    _ => match h.modified_sym().key_char() { Some(c) if !c.is_control() => Key::Char(c), _ => Key::Nothing },
                });
            }
            // Tecla Windows por su posición física (evdev KEY_LEFTMETA/KEY_RIGHTMETA = xkb 133/134): así abre Inicio
            // aunque la distribución (p. ej. variantes de Mac) cambie sus símbolos; una Alt física nunca lo abre.
            let raw = code.raw();
            let win_key = raw == 133 || raw == 134
                || ((sym == ks::KEY_Super_L || sym == ks::KEY_Super_R) && raw != 64 && raw != 108);
            if raw == 133 || raw == 134 { st.win_down = pressed; }
            // capa de recorte abierta: Escape la cierra y el resto del teclado no llega a nadie
            if st.shell.snip.is_some() {
                return FilterResult::Intercept(if pressed && sym == ks::KEY_Escape { Key::Esc } else { Key::Nothing });
            }
            // escritorio remoto a pantalla completa: el teclado entero (tecla Windows, Alt+Tab…) es del otro equipo,
            // salvo cambiar de consola; se sale con Ctrl+Alt+Intro o con la barra de arriba
            if st.shell.full && !st.shell.any_popup() && st.focused().is_some_and(|w| Self::is_full(&w) && crate::state::title_of(&w).1 == "buzz-rdp-session") {
                st.super_alone = false;
                if pressed && m.ctrl && m.alt && (ks::KEY_XF86Switch_VT_1..=ks::KEY_XF86Switch_VT_12).contains(&sym) {
                    return FilterResult::Intercept(Key::Vt((sym - ks::KEY_XF86Switch_VT_1 + 1) as i32));
                }
                return FilterResult::Forward;
            }
            if win_key {
                if pressed { st.super_alone = true; st.tabbing = None; return FilterResult::Intercept(Key::Nothing); }
                let alone = std::mem::take(&mut st.super_alone);
                return FilterResult::Intercept(if alone { Key::Launcher } else { Key::Nothing });
            }
            if pressed { st.super_alone = false; }
            // atajos globales
            let m_logo = m.logo || st.win_down;
            if !m.alt && !m_logo { st.tabbing = None; }
            if pressed {
                // capturas: Impr Pant / Win+Mayús+S → recorte; Win+Impr Pant → pantalla; Alt+Impr Pant → ventana
                let print = raw == 107 || sym == ks::KEY_Print || sym == ks::KEY_Sys_Req;
                if print { return FilterResult::Intercept(Key::Snip(if m_logo { 1 } else if m.alt { 2 } else { 0 })); }
                if m_logo && m.shift && (sym == ks::KEY_s || sym == ks::KEY_S) { return FilterResult::Intercept(Key::Snip(0)); }
                // grabar: Win+Alt+R (toda la pantalla, o parar) y Win+Mayús+R (elegir zona)
                if m_logo && (m.alt != m.shift) && !m.ctrl && (sym == ks::KEY_r || sym == ks::KEY_R) { return FilterResult::Intercept(Key::Rec(m.alt)); }
                // atajos de Windows: Win+E Explorador, Win+I Configuración, Win+D escritorio, Ctrl+Mayús+Esc Administrador de tareas
                if m_logo && !m.shift && (sym == ks::KEY_e || sym == ks::KEY_E) { return FilterResult::Intercept(Key::Spawn("buzz-files")); }
                if m_logo && !m.shift && (sym == ks::KEY_i || sym == ks::KEY_I) { return FilterResult::Intercept(Key::Spawn("buzz-settings")); }
                if m_logo && !m.ctrl && !m.alt {
                    let k = match sym {
                        ks::KEY_l | ks::KEY_L => Some(Key::Lock),
                        ks::KEY_v | ks::KEY_V => Some(Key::Clips),
                        ks::KEY_p | ks::KEY_P => Some(Key::Project),
                        ks::KEY_r | ks::KEY_R | ks::KEY_s => Some(Key::Launcher),
                        ks::KEY_a | ks::KEY_A => Some(Key::Quick),
                        ks::KEY_n | ks::KEY_N => Some(Key::Calendar),
                        ks::KEY_x | ks::KEY_X => Some(Key::Menu),
                        ks::KEY_m | ks::KEY_M | ks::KEY_Home => Some(Key::MinAll),
                        ks::KEY_Left if m.shift => Some(Key::Screen(-1)), ks::KEY_Right if m.shift => Some(Key::Screen(1)),
                        ks::KEY_Left => Some(Key::Snap(true)), ks::KEY_Right => Some(Key::Snap(false)),
                        ks::KEY_Tab => Some(Key::Cycle), ks::KEY_ISO_Left_Tab => Some(Key::CycleBack),
                        // por posición: el «1» del teclado es evdev 2 (xkb 10) en cualquier distribución
                        _ => (10..=18).contains(&raw).then(|| Key::Task(raw as usize - 10)),
                    };
                    if let Some(k) = k { return FilterResult::Intercept(k); }
                }
                if m.ctrl && m.alt && (sym == ks::KEY_t || sym == ks::KEY_T) { return FilterResult::Intercept(Key::Terminal); }
                if m.ctrl && m.alt && sym == ks::KEY_Delete { return FilterResult::Intercept(Key::Spawn("buzz-monitor")); }
                if m.alt && sym == ks::KEY_ISO_Left_Tab { return FilterResult::Intercept(Key::CycleBack); }
                if m_logo && (sym == ks::KEY_d || sym == ks::KEY_D) { return FilterResult::Intercept(Key::Desktop); }
                if m.ctrl && m.shift && sym == ks::KEY_Escape { return FilterResult::Intercept(Key::Spawn("buzz-monitor")); }
                // teclas multimedia de volumen (ALSA)
                match sym {
                    ks::KEY_XF86AudioRaiseVolume => return FilterResult::Intercept(Key::Vol(5)),
                    ks::KEY_XF86AudioLowerVolume => return FilterResult::Intercept(Key::Vol(-5)),
                    ks::KEY_XF86AudioMute => return FilterResult::Intercept(Key::Vol(0)),
                    ks::KEY_XF86AudioPlay | ks::KEY_XF86AudioPause => return FilterResult::Intercept(Key::Spawn("buzz-music --toggle")),
                    ks::KEY_XF86AudioNext => return FilterResult::Intercept(Key::Spawn("buzz-music --next")),
                    ks::KEY_XF86AudioPrev => return FilterResult::Intercept(Key::Spawn("buzz-music --prev")),
                    ks::KEY_XF86Calculator => return FilterResult::Intercept(Key::Spawn("buzz-calc")),
                    ks::KEY_XF86AudioStop => return FilterResult::Intercept(Key::Spawn("buzz-music --stop")),
                    _ => {}
                }
                if m.ctrl && m.alt && (ks::KEY_XF86Switch_VT_1..=ks::KEY_XF86Switch_VT_12).contains(&sym) {
                    return FilterResult::Intercept(Key::Vt((sym - ks::KEY_XF86Switch_VT_1 + 1) as i32));
                }
                if m.ctrl && m.alt && sym == ks::KEY_BackSpace { return FilterResult::Intercept(Key::Quit); }
                if m_logo && sym == ks::KEY_Return { return FilterResult::Intercept(Key::Terminal); }
                if (m_logo && (sym == ks::KEY_q || sym == ks::KEY_Q)) || (m.alt && sym == ks::KEY_F4) { return FilterResult::Intercept(Key::Close); }
                if m_logo && sym == ks::KEY_Up { return FilterResult::Intercept(Key::Max); }
                if m_logo && sym == ks::KEY_Down { return FilterResult::Intercept(Key::Min); }
                if m.alt && sym == ks::KEY_Tab { return FilterResult::Intercept(Key::Cycle); }
                if m_logo && sym == ks::KEY_space { return FilterResult::Intercept(Key::Launcher); }
                // Ctrl+Esc abre Inicio como en Windows (útil si el anfitrión de la VM se queda la tecla Windows)
                if m.ctrl && !m.shift && sym == ks::KEY_Escape { return FilterResult::Intercept(Key::Launcher); }
            }
            // con el lanzador abierto el teclado es suyo
            if st.shell.any_popup() {
                if !pressed { return FilterResult::Intercept(Key::Nothing); }
                let clips = st.shell.clips.open;
                return FilterResult::Intercept(match sym {
                    ks::KEY_Up if clips => Key::Nav(-1), ks::KEY_Down | ks::KEY_Tab if clips => Key::Nav(1), ks::KEY_Delete if clips => Key::Del,
                    ks::KEY_Escape => Key::Esc,
                    ks::KEY_Return | ks::KEY_KP_Enter => Key::Enter,
                    ks::KEY_BackSpace => Key::Back,
                    _ => match h.modified_sym().key_char() { Some(c) if !c.is_control() && st.shell.launcher => Key::Char(c), _ => Key::Nothing },
                });
            }
            FilterResult::Forward
        });
        let Some(key) = key else { return };
        // la app no ve las teclas que se queda el escritorio, pero sí tiene que saber qué modificadores quedan: si no, tras
        // Win+Alt+R seguiría creyendo que Windows está pulsada y no escribiría nada
        if matches!(key, Key::Nothing) { if let Some(f) = kb.current_focus() { use smithay::input::keyboard::KeyboardTarget; let m = kb.modifier_state(); f.modifiers(&self.seat.clone(), self, m, serial); } }
        if matches!(key, Key::Esc) && self.shell.greeter.as_ref().is_some_and(|g| g.ask.is_some()) { self.admin_cancel(); return; }
        if let Some(g) = self.shell.greeter.as_mut() {
            match key {
                Key::Char(c) => { if !g.unlocked { g.unlocked = true; } if !g.busy && g.pw.chars().count() < 256 { g.pw.push(c); g.error = None; } }
                Key::Back => { g.pw.pop(); }
                Key::Enter => { if !g.unlocked { g.unlocked = true; } else { g.submit(); } }
                Key::Esc => { if g.power { g.power = false; } else if !g.pw.is_empty() { g.pw.clear(); } else if !g.busy { g.unlocked = false; } }
                Key::Nav(d) => { let n = g.users.len() as i32; let i = (g.sel as i32 + d).rem_euclid(n) as usize; g.select(i); }
                Key::Vt(n) => if let Backend::Udev(u) = &mut self.backend { u.change_vt(n); },
                _ => { g.unlocked = true; }
            }
            self.shell.dirty = true;
            return;
        }
        if let Key::Snip(k) = key {
            match k { 0 => self.snip_start(crate::snip::Mode::Rect, None, None), 1 => self.snip_now(false), _ => self.snip_now(true) }
            return;
        }
        if let Key::Rec(all) = key {
            if self.rec.is_some() { self.rec_stop(); } else if all { self.rec_start(None, false); } else { self.snip_start(crate::snip::Mode::Rect, None, Some(false)); }
            return;
        }
        if self.shell.snip.is_some() {
            if matches!(key, Key::Esc) { self.snip_cancel(); }
            return;
        }
        let sh = &mut self.shell;
        match key {
            Key::Snip(_) | Key::Rec(_) => {}
            Key::Spawn(c) => { sh.close_popups(); crate::shell::spawn(c); }
            Key::Vol(0) => { crate::volume::send(crate::volume::Cmd::Toggle); sh.dirty = true; }
            Key::Vol(d) => { crate::volume::send(crate::volume::Cmd::Step(d)); sh.dirty = true; }
            Key::Desktop => self.action(Action::ShowDesktop),
            Key::Launcher if sh.tv => { sh.hover = None; self.tv_home(); }
            Key::Launcher => { sh.toggle_start(); sh.hover = None; }
            Key::Char(c) => { sh.query.push(c); sh.hover = None; sh.all_apps = false; sh.scroll = 0; }
            Key::Back => { sh.query.pop(); }
            Key::Esc => {
                if sh.power.is_some() { sh.power = None; }
                else if sh.launcher && !sh.query.is_empty() { sh.query.clear(); }
                else if sh.launcher && sh.all_apps { sh.all_apps = false; sh.scroll = 0; }
                else { sh.close_popups(); }
            }
            Key::Enter if sh.clips.open => { let id = sh.clips.list.get(sh.clips.sel).map(|c| c.id); if let Some(id) = id { self.clip_use(id); } }
            Key::Clips => self.clip_toggle(),
            Key::Nav(d) if sh.clips.open => sh.clips.step(d),
            Key::Del => if let Some(id) = sh.clips.list.get(sh.clips.sel).map(|c| c.id) { sh.clips.remove(id); },
            Key::Enter => {
                if sh.launcher {
                    if let Some(&i) = sh.filtered().first() { self.action(Action::Launch(i)); }
                    else {
                        // como «Ejecutar»: si no es una app pero sí un programa, se lanza
                        let q = sh.query.trim().to_string();
                        let bin = q.split_whitespace().next().unwrap_or("").to_string();
                        let has = !bin.is_empty() && !bin.contains('/') && std::env::var("PATH").unwrap_or_default().split(':').any(|d| std::path::Path::new(d).join(&bin).is_file());
                        if has { sh.close_popups(); spawn(&q); }
                    }
                }
            }
            Key::Terminal => self.action(Action::Terminal),
            Key::Close => self.close_focused(),
            Key::Max => if let Some(w) = self.focused().filter(|w| !Self::is_full(w) && !Self::is_maximized(w)) { self.maximize(&w, true); },
            // Win+↓: de maximizada o ajustada a su tamaño normal, y de ahí a la barra
            Key::Min => if let Some(w) = self.focused() {
                if !Self::is_full(&w) && (Self::is_maximized(&w) || wdata(&w, |d| d.snapped.is_some())) { self.maximize(&w, false); } else { self.minimize(&w); }
            },
            Key::Cycle => self.cycle(1),
            Key::CycleBack => self.cycle(-1),
            Key::Lock => self.lock(),
            Key::Project => { let (w, h) = self.output_size(); let m = self.shell.project_menu(); let open = self.shell.ctx.is_some(); self.shell.close_popups(); if !open { self.shell.open_ctx(w - 300, h - crate::shell::TB_H - 8, m); } }
            Key::Screen(d) => if let Some(w) = self.focused() { self.to_next_screen(&w, d); },
            Key::Quick => self.action(Action::Quick),
            Key::Calendar => self.action(Action::Calendar),
            Key::Menu => { let (w, h) = sh.size; let m = sh.taskbar_menu(); sh.close_popups(); sh.open_ctx(w / 2, h - crate::shell::TB_H - 8, m); }
            Key::Task(n) => if let Some(a) = sh.task_action(n) { self.action(a); },
            Key::Snap(left) => if let Some(w) = self.focused().filter(|w| !Self::is_full(w)) { self.snap(&w, left); },
            Key::MinAll => { sh.close_popups(); for w in self.space.elements().cloned().collect::<Vec<_>>() { self.minimize(&w); } }
            Key::Quit => { crate::shell::mark_logout(); self.signal.stop(); }
            Key::Vt(n) => if let Backend::Udev(u) = &mut self.backend { u.change_vt(n); },
            Key::Nav(_) | Key::Nothing => {}
        }
        self.shell.dirty = true;
    }

    /// Menú contextual para un elemento del shell (clic derecho sobre una zona con acción)
    fn context_for(&mut self, a: Action, x: i32, y: i32, on_taskbar: bool) {
        let sh = &mut self.shell;
        let items = match a {
            Action::Window(i) if on_taskbar => { let app = sh.windows.get(i).and_then(|w| sh.app_for(w)); sh.task_menu(app, Some(i)) }
            Action::Launch(ai) if on_taskbar => sh.task_menu(Some(ai), None),
            Action::Launch(ai) => sh.start_menu_for(ai),
            Action::OpenFile(ref p) if sh.launcher => sh.recent_menu(p),
            _ if on_taskbar => sh.taskbar_menu(),
            _ => return,
        };
        // los de la barra se abren por encima de ella
        sh.open_ctx(x, if on_taskbar { sh.size.1 - crate::shell::TB_H - 6 } else { y }, items);
    }

    /// Clics en la capa de recorte: arrastrar (rectángulo), elegir ventana o pantalla, clic derecho cancela
    fn snip_button(&mut self, button: u32, state: ButtonState) {
        use crate::snip::Mode;
        let p = self.pointer_location;
        let pi = p.to_i32_round::<i32>();
        let pressed = state == ButtonState::Pressed;
        if button == BTN_RIGHT { if pressed { self.snip_cancel(); } return; }
        if button != BTN_LEFT { return; }
        let Some(mode) = self.shell.snip.as_ref().map(|s| s.mode) else { return };
        if pressed {
            if let Some(a) = self.shell.hit(p) { self.action(a); return; }
            match mode {
                Mode::Rect => if let Some(s) = self.shell.snip.as_mut() { s.anchor = Some((pi.x, pi.y)); s.cur = (pi.x, pi.y); },
                Mode::Window => if self.shell.snip.as_ref().is_some_and(|s| s.selection().is_some()) { self.snip_finish(); },
                Mode::Full => self.snip_finish(),
            }
        } else if mode == Mode::Rect && self.shell.snip.as_ref().is_some_and(|s| s.anchor.is_some()) {
            if self.shell.snip.as_ref().is_some_and(|s| s.selection().is_some()) { self.snip_finish(); }
            else if let Some(s) = self.shell.snip.as_mut() { s.anchor = None; }
        }
        self.shell.dirty = true;
    }

    pub fn action(&mut self, a: Action) {
        let sh = &mut self.shell;
        sh.dirty = true;
        // elegir algo cierra el menú contextual
        sh.ctx = None;
        match a {
            Action::Nop | Action::VolBar => {}
            Action::Drives => {
                let open = sh.ctx.is_some();
                sh.close_popups();
                if !open { let (x, m) = (sh.drives_x, sh.drives_menu()); let h = sh.size.1; sh.open_ctx(x, h - crate::shell::TB_H - 8, m); }
            }
            Action::Eject(id) => { sh.close_popups(); crate::tray::eject(id); }
            Action::VolMute => { crate::volume::send(crate::volume::Cmd::Toggle); self.shell.dirty = true; }
            Action::SnipMode(m) => {
                let mode = [crate::snip::Mode::Rect, crate::snip::Mode::Window, crate::snip::Mode::Full][(m as usize).min(2)];
                if let Some(s) = self.shell.snip.as_mut() { s.mode = mode; s.anchor = None; }
                if mode == crate::snip::Mode::Full { self.snip_finish(); }
            }
            Action::RecStop => self.rec_stop(),
            Action::SnipCancel => self.snip_cancel(),
            Action::NoteClose(id) => crate::notify::close(id),
            Action::NotesClear => { crate::notify::clear(); sh.note_scroll = 0; }
            Action::NoteDnd => crate::notify::toggle_dnd(),
            Action::NoteAct(id, key) => {
                let Some(n) = crate::notify::invoke(id, &key) else { return };
                sh.close_popups();
                match n.click {
                    crate::notify::Click::Capture(p) => self.action(Action::OpenCapture(p)),
                    crate::notify::Click::Open(p) => crate::shell::open_file(&p),
                    crate::notify::Click::Run(c) => spawn(&c),
                    crate::notify::Click::App => {
                        // la ventana de la app que avisó, delante
                        let app = sh.app_named(&n.app);
                        if let Some(w) = sh.windows.iter().find(|w| app.is_some() && sh.app_for(w) == app).cloned() {
                            if w.minimized { self.restore(&w.window); } else { self.focus(Some(w.window)); }
                        }
                    }
                }
            }
            Action::OpenCapture(p) => {
                let q = p.replace('\'', "'\\''");
                crate::shell::spawn(&if p.is_empty() { "buzz-snip".to_string() } else { format!("buzz-snip '{q}'") });
            }
            Action::Pin(id) => sh.set_pinned(&id, true),
            Action::Unpin(id) => sh.set_pinned(&id, false),
            Action::StartMove(id, d) => sh.start_move(&id, d),
            Action::CloseAll(ai) => for w in sh.windows.iter().filter(|w| sh.app_for(w) == Some(ai)) { if let Some(t) = w.window.toplevel() { t.send_close(); } },
            Action::StartPin(id) => sh.set_start_pinned(&id, true),
            Action::StartUnpin(id) => sh.set_start_pinned(&id, false),
            Action::Refresh => { sh.wallpaper = None; sh.apps = crate::shell::load_apps(&mut sh.icons); }
            Action::WinMin(i) | Action::WinMax(i) | Action::WinClose(i) => {
                let Some(info) = sh.windows.get(i).cloned() else { return };
                match a {
                    Action::WinMin(_) => self.minimize(&info.window),
                    Action::WinMax(_) => { let m = Self::is_maximized(&info.window); if info.minimized { self.restore(&info.window); } self.maximize(&info.window, !m); }
                    _ => { if let Some(t) = info.window.toplevel() { t.send_close(); } }
                }
            }
            Action::Launcher if sh.tv => self.tv_home(),
            Action::Launcher => sh.toggle_start(),
            Action::Quick => { let o = !sh.quick; sh.close_popups(); sh.quick = o; }
            Action::Clip(id) => self.clip_use(id), Action::ClipDel(id) => sh.clips.remove(id), Action::ClipPin(id) => sh.clips.pin(id), Action::ClipClear => sh.clips.clear(),
            Action::Calendar => { let o = !sh.calendar; sh.close_popups(); sh.calendar = o; sh.cal_offset = 0; sh.note_scroll = 0; if o { crate::notify::read_all(); crate::notify::hide_popups(); } }
            Action::CalMove(d) => sh.cal_offset += d,
            Action::AllApps => { sh.all_apps = !sh.all_apps; sh.scroll = 0; sh.power = None; }
            Action::Power => { sh.power = if sh.power.is_some() { None } else { sh.power_anchor }; }
            Action::Launch(i) => { spawn(&sh.apps[i].exec); sh.close_popups(); }
            Action::Run(cmd) => {
                if cmd == "@search" { if !sh.launcher { sh.toggle_start(); } }
                else { spawn(&cmd); sh.close_popups(); }
            }
            Action::OpenFile(p) => { crate::shell::open_file(&p); sh.close_popups(); }
            Action::Window(i) => {
                let Some(info) = sh.windows.get(i).cloned() else { return };
                sh.close_popups();
                if info.minimized { self.restore(&info.window); }
                else if info.focused { self.minimize(&info.window); }
                else { self.focus(Some(info.window)); }
            }
            Action::Lock => self.lock(),
            Action::Project(l) => {
                self.shell.close_popups();
                let r = self.screen_cmd(&["layout", &l]);
                if let Some(e) = r.strip_prefix("error ") { let mut e = e.to_string(); if let Some(c) = e.get_mut(0..1) { c.make_ascii_uppercase(); } crate::notify::post("Pantalla", "video-display", "No se ha cambiado", &format!("{e}."), crate::notify::Click::App, false); } else { self.screen_cmd(&["save"]); }
            }
            Action::Tablet => { let t = sh.tablet(); sh.set_tablet(!t); self.relayout(); }
            Action::Night => { let n = !sh.night; sh.set_night(n); }
            Action::Terminal => { sh.close_popups(); spawn(&crate::shell::terminal()); }
            Action::ShowDesktop => {
                sh.close_popups();
                let ws: Vec<_> = self.space.elements().cloned().collect();
                if ws.is_empty() {
                    // si ya está todo minimizado, se restaura
                    for w in self.shell.minimized.clone() { self.restore(&w); }
                } else { for w in ws { self.minimize(&w); } }
            }
            Action::Logout => { crate::shell::mark_logout(); self.signal.stop(); }
            Action::AskNo => self.admin_cancel(),
            Action::DeskSort => { sh.close_popups(); sh.desk_sort(); }
            Action::Trash => { sh.close_popups(); spawn("buzz-files --trash"); }
            Action::GUnlock | Action::GUser(_) | Action::GSubmit | Action::GPower | Action::GPoweroff | Action::GReboot => {
                let Some(g) = sh.greeter.as_mut() else { return };
                match a {
                    Action::GUnlock => g.unlocked = true,
                    Action::GUser(i) => g.select(i),
                    Action::GSubmit => g.submit(),
                    Action::GPower => g.power = !g.power,
                    Action::GPoweroff => { g.power = false; g.request("POWEROFF"); }
                    _ => { g.power = false; g.request("REBOOT"); }
                }
            }
            // bpower: ayudante setuid para que los usuarios normales puedan apagar
            Action::Reboot => { sh.close_popups(); spawn("bpower reboot || reboot"); }
            Action::Poweroff => { sh.close_popups(); spawn("bpower poweroff || poweroff"); }
        }
    }

    /// Ventana (y zona del marco) bajo el puntero, de arriba a abajo
    pub fn frame_hit(&self, p: Point<f64, Logical>) -> Option<(Window, Frame)> {
        let tablet = self.shell.tablet();
        for w in self.space.elements().rev() {
            let Some(geo) = self.space.element_geometry(w) else { continue };
            let deco = self.has_deco(w);
            let fixed = tablet || Self::is_maximized(w) || Self::is_full(w);
            // los primeros píxeles de la barra de título también estiran por arriba
            let on_top = deco && !fixed && p.y < (geo.loc.y - TITLE_H + 4) as f64;
            if deco && !on_top { if let Some(i) = titlebar_hit(geo, p) { return Some((w.clone(), Frame::Title(i))); } }
            if geo.to_f64().contains(p) { return Some((w.clone(), Frame::Inside)); }
            // el popup (menús) cae fuera de la geometría: lo resuelve element_under
            if !fixed {
                let top = geo.loc.y - if deco { TITLE_H } else { 0 };
                let outer = Rectangle::<i32, Logical>::new((geo.loc.x - EDGE, top - EDGE).into(), (geo.size.w + 2 * EDGE, geo.loc.y + geo.size.h - top + 2 * EDGE).into());
                if outer.to_f64().contains(p) {
                    let mut e = ResizeEdge::empty();
                    let (l, r, t, b) = (p.x - geo.loc.x as f64, (geo.loc.x + geo.size.w) as f64 - p.x, p.y - top as f64, (geo.loc.y + geo.size.h) as f64 - p.y);
                    if l < 0.0 { e |= ResizeEdge::LEFT; }
                    if r <= 0.0 { e |= ResizeEdge::RIGHT; }
                    if t < 0.0 || on_top { e |= ResizeEdge::TOP; }
                    if b <= 0.0 { e |= ResizeEdge::BOTTOM; }
                    // cerca de una esquina cuentan los dos lados
                    const C: f64 = 16.0;
                    if e.intersects(ResizeEdge::TOP | ResizeEdge::BOTTOM) { if l < C { e |= ResizeEdge::LEFT; } else if r < C { e |= ResizeEdge::RIGHT; } }
                    else if !e.is_empty() { if t < C { e |= ResizeEdge::TOP; } else if b < C { e |= ResizeEdge::BOTTOM; } }
                    if !e.is_empty() { return Some((w.clone(), Frame::Edge(e))); }
                }
            }
            if self.space.element_under(p).map(|(e, _)| e == w).unwrap_or(false) { return Some((w.clone(), Frame::Inside)); }
        }
        None
    }

    pub fn on_motion(&mut self, p: Point<f64, Logical>, time: u32) {
        self.pointer_location = p;
        // recortando: el puntero es de la capa de recorte
        if let Some(s) = self.shell.snip.as_mut() {
            let pi = p.to_i32_round::<i32>();
            s.cur = (pi.x, pi.y);
            let hover = self.shell.hit(p);
            if hover != self.shell.hover { self.shell.hover = hover; }
            self.shell.dirty = true;
            return;
        }
        if self.shell.desk_dragging() { self.shell.desk_motion((p.x as i32, p.y as i32)); return; }
        if self.shell.task_drag.is_some() { self.shell.task_motion(p.x as i32); return; }
        if self.shell.vol_drag { self.shell.vol_to(p.x); self.shell.dirty = true; return; }
        let serial = SERIAL_COUNTER.next_serial();
        let ptr = self.seat.get_pointer().unwrap();
        let under = match self.frame_hit(p) {
            // bloqueado: las ventanas de debajo no se enteran del ratón
            _ if self.shell.greeter.is_some() => None,
            Some((_, Frame::Title(_))) | Some((_, Frame::Edge(_))) => None,
            _ => self.surface_under(p),
        };
        ptr.motion(self, under.clone(), &MotionEvent { location: p, serial, time });
        ptr.frame(self);
        self.hold_pointer(under);
        // forma del puntero en los bordes (mientras se arrastra se queda la que había)
        if !ptr.is_grabbed() {
            self.shell.edge_cursor = match self.frame_hit(p) { Some((_, Frame::Edge(e))) if !self.shell.covers(p) => Some(edge_cursor(e)), _ => None };
        }
        // resaltados
        let hover = if ptr.is_grabbed() { None } else { self.shell.hit(p) };
        if hover != self.shell.hover { self.shell.hover = hover; self.shell.dirty = true; }
        let deco_hover = match self.frame_hit(p) { Some((w, Frame::Title(i))) if i < 3 && !self.shell.covers(p) => Some((w, i)), _ => None };
        for w in self.space.elements() {
            let h = deco_hover.as_ref().filter(|(dw, _)| dw == w).map(|(_, i)| *i);
            wdata(w, |d| d.deco_hover = h);
        }
    }

    /// Un programa ha pedido quedarse con el puntero: solo mientras su ventana tenga el foco (Alt+Tab o la tecla Windows lo sueltan)
    pub fn hold_pointer(&mut self, under: Option<(smithay::reexports::wayland_server::protocol::wl_surface::WlSurface, Point<f64, Logical>)>) {
        use smithay::wayland::pointer_constraints::with_pointer_constraint;
        let Some((s, at)) = under else { return };
        let ptr = self.seat.get_pointer().unwrap();
        let mut root = s.clone(); while let Some(p) = smithay::wayland::compositor::get_parent(&root) { root = p; }
        if self.focused().and_then(|w| w.toplevel().map(|t| t.wl_surface().clone())) != Some(root) { return; }
        let here = (self.pointer_location - at).to_i32_round::<i32>();
        with_pointer_constraint(&s, &ptr, |c| if let Some(c) = c { if !c.is_active() && c.region().is_none_or(|r| r.contains(here)) { c.activate(); } });
    }

    /// Clic fuera de la aplicación dueña de un menú abierto: se le avisa para que lo cierre
    /// (si el clic cae en la propia aplicación, lo recibe ella y decide)
    fn dismiss_app_popups(&mut self, p: Point<f64, Logical>) {
        use smithay::reexports::wayland_server::Resource;
        use smithay::desktop::{PopupKind, PopupManager};
        let target = self.surface_under(p).and_then(|(s, _)| s.client()).map(|c| c.id());
        for w in self.space.elements() {
            let Some(root) = w.toplevel().map(|t| t.wl_surface().clone()) else { continue };
            if root.client().map(|c| c.id()) == target { continue; }
            // del submenú más interior hacia fuera
            let open: Vec<_> = PopupManager::popups_for_surface(&root).map(|(k, _)| k).collect();
            for k in open.into_iter().rev() { if let PopupKind::Xdg(x) = k { x.send_popup_done(); } }
        }
    }

    pub fn on_button(&mut self, button: u32, state: ButtonState, time: u32) {
        if self.shell.snip.is_some() { self.snip_button(button, state); return; }
        let serial = SERIAL_COUNTER.next_serial();
        let ptr = self.seat.get_pointer().unwrap();
        let p = self.pointer_location;
        let mut grab: Option<(Window, Option<ResizeEdge>)> = None;
        if state == ButtonState::Pressed && !ptr.is_grabbed() {
            let hit = self.shell.hit(p);
            self.shell.desk_clear();
            tracing::debug!(?p, ?hit, launcher = self.shell.launcher, "clic");
            let pi = p.to_i32_round::<i32>();
            let on_taskbar = self.shell.on_bar(pi);
            // clic derecho fuera de un menú contextual abierto: se cierra y se abre el nuevo
            if button == BTN_RIGHT && self.shell.ctx.is_some() && !self.shell.ctx_rect().contains(pi) {
                self.shell.ctx = None; self.shell.dirty = true;
            }
            let hit = if button == BTN_RIGHT && self.shell.ctx.is_none() { self.shell.hit(p) } else { hit };
            if let Some(a) = hit {
                if button == BTN_LEFT && a == Action::VolBar { self.shell.vol_drag = true; self.shell.vol_to(p.x); self.shell.dirty = true; }
                else if button == BTN_LEFT && on_taskbar && self.shell.task_press(&a, pi.x) {}
                else if button == BTN_LEFT { self.action(a); }
                else if button == BTN_RIGHT && self.shell.greeter.is_none() { self.context_for(a, pi.x, pi.y, on_taskbar); }
            } else if button == BTN_RIGHT && self.shell.greeter.is_none() && on_taskbar && !self.shell.any_popup() {
                let m = self.shell.taskbar_menu(); let y = self.shell.size.1 - crate::shell::TB_H - 6; self.shell.open_ctx(pi.x, y, m);
            } else if self.shell.any_popup() && !self.shell.covers(p) {
                // clic fuera de un menú: se cierra (y el clic no pasa a la ventana)
                self.shell.close_popups();
            } else if self.shell.power.is_some() {
                self.shell.power = None; self.shell.dirty = true;
            } else if self.shell.covers(p) {
                // clic en la barra fuera de los botones
            } else if let Some((w, f)) = self.frame_hit(p) {
                self.focus(Some(w.clone()));
                let logo = self.seat.get_keyboard().unwrap().modifier_state().logo;
                match f {
                    Frame::Title(0) if button == BTN_LEFT => { if let Some(t) = w.toplevel() { t.send_close(); } }
                    Frame::Title(1) if button == BTN_LEFT => { let m = Self::is_maximized(&w); self.maximize(&w, !m); }
                    Frame::Title(2) if button == BTN_LEFT => self.minimize(&w),
                    Frame::Title(_) if button == BTN_LEFT => {
                        let now = Instant::now();
                        let double = self.last_click.as_ref().is_some_and(|(t, lw)| lw == &w && now - *t < Duration::from_millis(400));
                        if double { self.last_click = None; let m = Self::is_maximized(&w); self.maximize(&w, !m); }
                        else { self.last_click = Some((now, w.clone())); grab = Some((w, None)); }
                    }
                    Frame::Edge(e) if button == BTN_LEFT => grab = Some((w, Some(e))),
                    Frame::Inside if logo && button == BTN_LEFT => grab = Some((w, None)),
                    Frame::Inside if logo && button == BTN_RIGHT => grab = Some((w, Some(ResizeEdge::BOTTOM_RIGHT))),
                    Frame::Title(_) if button == BTN_RIGHT => {
                        if let Some(i) = self.shell.windows.iter().position(|wi| wi.window == w) {
                            let m = self.shell.window_menu(i, Self::is_maximized(&w));
                            self.shell.open_ctx(pi.x, pi.y, m);
                        }
                    }
                    _ => {}
                }
            } else if self.shell.greeter.is_none() && button == BTN_LEFT {
                // un icono del escritorio: un clic lo selecciona (y se puede arrastrar), dos lo abren
                if let Some(a) = self.shell.desk_press((pi.x, pi.y)) { self.action(a); }
            } else if let Some(m) = if button == BTN_RIGHT && self.shell.greeter.is_none() { self.shell.desk_menu((pi.x, pi.y)) } else { None } {
                self.shell.open_ctx(pi.x, pi.y, m);
            } else if button == BTN_RIGHT && self.shell.greeter.is_none() {
                // escritorio (sin ventana debajo)
                let m = self.shell.desktop_menu(); self.shell.open_ctx(pi.x, pi.y, m);
            }
        }
        if state == ButtonState::Released && button == BTN_LEFT {
            self.shell.vol_drag = false;
            self.shell.desk_release();
            if let Some(a) = self.shell.task_release() { self.action(a); }
        }
        if self.shell.greeter.is_some() && !ptr.is_grabbed() { return; }
        if state == ButtonState::Pressed { self.dismiss_app_popups(p); }
        ptr.button(self, &ButtonEvent { button, state, serial, time });
        ptr.frame(self);
        if let Some((w, edge)) = grab {
            let start = GrabStartData { focus: None, button, location: p };
            match edge { None => self.start_move(w, start, serial), Some(e) => self.start_resize(w, start, e, serial) }
        }
    }
}

/// Botón de un mando a distancia (código evdev) → tecla que entienden las apps de la tele.
fn tv_remote(k: u32) -> u32 {
    match k {
        352 | 353 => 28,  // OK, SELECT → Intro
        158 | 174 => 1,   // BACK, EXIT → Escape
        172 => 102,       // HOMEPAGE → Inicio (buzz-tv vuelve a su portada)
        // botones de apps (medidos en un Xiaomi RC): buzz-tv abre con F5-F10 su pantalla
        416 => 63,        // Netflix → F5, Música
        207 => 64,        // Prime Video → F6, Radio
        425 => 65,        // YouTube → F7, Vídeos
        216 => 66,        // Apps → F8, Tienda TV
        582 => 67,        // Asistente → F9, Ajustes
        150 => 68,        // Xiaomi TV → F10, TDT
        // botones del mando de la tele que llegan por HDMI (CEC, mapa rc-cec del kernel)
        618 | 619 | 139 => 102,   // menús de la tele → Inicio
        141 => 67,                // Configuración → F9, Ajustes
        164 | 200 | 201 => 57,    // reproducir y pausa → espacio
        166 => 1,                 // parar → Escape
        168 => 105, 208 => 106,   // rebobinar y avanzar → izquierda y derecha
        402 => 103, 403 => 108,   // canal + y − → arriba y abajo
        398 => 63, 399 => 64, 400 => 65, 401 => 66,   // rojo, verde, amarillo y azul → Música, Radio, Vídeos y Tienda TV
        512 => 11, k @ 513..=521 => k - 511,          // números
        k => k,
    }
}

#[cfg(test)]
mod tv_tests {
    #[test]
    fn mando() {
        assert_eq!([353, 158, 172, 106, 115].map(super::tv_remote), [28, 1, 102, 106, 115]);
        assert_eq!([416, 207, 425, 216, 582, 150].map(super::tv_remote), [63, 64, 65, 66, 67, 68]);
        // mando de la tele por HDMI-CEC
        assert_eq!([352, 174, 618, 201, 402, 398, 512, 513, 521].map(super::tv_remote), [28, 1, 102, 57, 103, 63, 11, 2, 10]);
    }
}
