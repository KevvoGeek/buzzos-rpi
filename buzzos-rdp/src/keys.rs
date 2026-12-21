//! Teclas: código evdev de Linux ↔ código de exploración de PC (conjunto 1) que usa RDP.
//! Los 1..=88 coinciden; las teclas «extendidas» (prefijo E0) van en esta tabla.
const EXT: [(u32, u8); 34] = [
    (96, 0x1c), (97, 0x1d), (98, 0x35), (99, 0x37), (100, 0x38), (102, 0x47), (103, 0x48), (104, 0x49), (105, 0x4b), (106, 0x4d),
    (107, 0x4f), (108, 0x50), (109, 0x51), (110, 0x52), (111, 0x53), (113, 0x20), (114, 0x2e), (115, 0x30), (125, 0x5b), (126, 0x5c),
    (127, 0x5d), (116, 0x5e), (142, 0x5f), (163, 0x19), (164, 0x22), (165, 0x10), (166, 0x24), (172, 0x32), (217, 0x65), (156, 0x66),
    (173, 0x67), (158, 0x6a), (159, 0x69), (155, 0x6c),
];
/// Teclas japonesas y brasileñas sin prefijo
const PLAIN: [(u32, u8); 5] = [(89, 0x73), (92, 0x79), (93, 0x70), (94, 0x7b), (124, 0x7d)];

pub fn to_scancode(evdev: u32) -> Option<(bool, u8)> {
    if (1..=83).contains(&evdev) || (86..=88).contains(&evdev) { return Some((false, evdev as u8)); }
    if let Some((_, s)) = EXT.iter().find(|k| k.0 == evdev) { return Some((true, *s)); }
    PLAIN.iter().find(|k| k.0 == evdev).map(|k| (false, k.1))
}
pub fn to_evdev(code: u8, extended: bool, extended1: bool) -> Option<u32> {
    if extended1 { return (code == 0x1d).then_some(119); } // Pausa = E1 1D 45
    if extended { return EXT.iter().find(|k| k.1 == code).map(|k| k.0); }
    if let Some((k, _)) = PLAIN.iter().find(|k| k.1 == code) { return Some(*k); }
    matches!(code, 1..=83 | 86..=88).then_some(code as u32)
}
