//! Codificador QR (ISO/IEC 18004) en Rust, sin dependencias.

#![forbid(unsafe_code)]

pub const MAX_TEXTO_QR: usize = 512;

pub const ZONA_SILENCIOSA: usize = 4;
const VERSION_MAX: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NivelCorreccion {
    L,
    M,
    Q,
    H,
}

impl NivelCorreccion {
    fn bits_formato(self) -> u32 {
        match self {
            NivelCorreccion::L => 0b01,
            NivelCorreccion::M => 0b00,
            NivelCorreccion::Q => 0b11,
            NivelCorreccion::H => 0b10,
        }
    }

    fn indice(self) -> usize {
        match self {
            NivelCorreccion::L => 0,
            NivelCorreccion::M => 1,
            NivelCorreccion::Q => 2,
            NivelCorreccion::H => 3,
        }
    }
}

const TABLA_BLOQUES: [[(usize, usize, usize, usize, usize); 4]; VERSION_MAX] = [
    [(7, 1, 19, 0, 0), (10, 1, 16, 0, 0), (13, 1, 13, 0, 0), (17, 1, 9, 0, 0)],

    [(10, 1, 34, 0, 0), (16, 1, 28, 0, 0), (22, 1, 22, 0, 0), (28, 1, 16, 0, 0)],

    [(15, 1, 55, 0, 0), (26, 1, 44, 0, 0), (18, 2, 17, 0, 0), (22, 2, 13, 0, 0)],

    [(20, 1, 80, 0, 0), (18, 2, 32, 0, 0), (26, 2, 24, 0, 0), (16, 4, 9, 0, 0)],

    [(26, 1, 108, 0, 0), (24, 2, 43, 0, 0), (18, 2, 15, 2, 16), (22, 2, 11, 2, 12)],

    [(18, 2, 68, 0, 0), (16, 4, 27, 0, 0), (24, 4, 19, 0, 0), (28, 4, 15, 0, 0)],

    [(20, 2, 78, 0, 0), (18, 4, 31, 0, 0), (18, 2, 14, 4, 15), (26, 4, 13, 1, 14)],

    [(24, 2, 97, 0, 0), (22, 2, 38, 2, 39), (22, 4, 18, 2, 19), (26, 4, 14, 2, 15)],

    [(30, 2, 116, 0, 0), (22, 3, 36, 2, 37), (20, 4, 16, 4, 17), (24, 4, 12, 4, 13)],

    [(18, 2, 68, 2, 69), (26, 4, 43, 1, 44), (24, 6, 19, 2, 20), (28, 6, 15, 2, 16)],

    [(20, 4, 81, 0, 0), (30, 1, 50, 4, 51), (28, 4, 22, 4, 23), (24, 3, 12, 8, 13)],

    [(24, 2, 92, 2, 93), (22, 6, 36, 2, 37), (26, 4, 20, 6, 21), (28, 7, 14, 4, 15)],

    [(26, 4, 107, 0, 0), (22, 8, 37, 1, 38), (24, 8, 20, 4, 21), (22, 12, 11, 4, 12)],

    [(30, 3, 115, 1, 116), (24, 4, 40, 5, 41), (20, 11, 16, 5, 17), (24, 11, 12, 5, 13)],

    [(22, 5, 87, 1, 88), (24, 5, 41, 5, 42), (30, 5, 24, 7, 25), (24, 11, 12, 7, 13)],

    [(24, 5, 98, 1, 99), (28, 7, 45, 3, 46), (24, 15, 19, 2, 20), (30, 3, 15, 13, 16)],

    [(28, 1, 107, 5, 108), (28, 10, 46, 1, 47), (28, 1, 22, 15, 23), (28, 2, 14, 17, 15)],

    [(30, 5, 120, 1, 121), (26, 9, 43, 4, 44), (28, 17, 22, 1, 23), (28, 2, 14, 19, 15)],

    [(28, 3, 113, 4, 114), (26, 3, 44, 11, 45), (26, 17, 21, 4, 22), (26, 9, 13, 16, 14)],

    [(28, 3, 107, 5, 108), (26, 3, 41, 13, 42), (30, 15, 24, 5, 25), (28, 15, 15, 10, 16)],
];

const TOTAL_CODEWORDS: [usize; VERSION_MAX] = [26, 44, 70, 100, 134, 172, 196, 242, 292, 346, 404, 466, 532, 581, 655, 733, 815, 901, 991, 1085];

const ALINEAMIENTO: [&[usize]; VERSION_MAX] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
    &[6, 30, 54],
    &[6, 32, 58],
    &[6, 34, 62],
    &[6, 26, 46, 66],
    &[6, 26, 48, 70],
    &[6, 26, 50, 74],
    &[6, 30, 54, 78],
    &[6, 30, 56, 82],
    &[6, 30, 58, 86],
    &[6, 34, 62, 90],
];

struct TablasGf {
    exp: [u8; 512],
    log: [u8; 256],
}

const fn construir_tablas_gf() -> TablasGf {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x: u32 = 1;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11D;
        }
        i += 1;
    }
    let mut j = 255;
    while j < 512 {
        exp[j] = exp[j - 255];
        j += 1;
    }
    TablasGf { exp, log }
}

static GF: TablasGf = construir_tablas_gf();

fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        GF.exp[GF.log[a as usize] as usize + GF.log[b as usize] as usize]
    }
}

fn rs_divisor(grado: usize) -> Vec<u8> {
    let mut d = vec![0u8; grado];
    d[grado - 1] = 1;
    let mut raiz: u8 = 1;
    for _ in 0..grado {
        for j in 0..grado {
            d[j] = gf_mul(d[j], raiz);
            if j + 1 < grado {
                d[j] ^= d[j + 1];
            }
        }
        raiz = gf_mul(raiz, 0x02);
    }
    d
}

fn rs_resto(datos: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut r = vec![0u8; divisor.len()];
    for &b in datos {
        let factor = b ^ r[0];
        r.rotate_left(1);
        let ultimo = r.len() - 1;
        r[ultimo] = 0;
        for (i, &c) in divisor.iter().enumerate() {
            r[i] ^= gf_mul(c, factor);
        }
    }
    r
}

fn bits_formato(nivel: NivelCorreccion, mascara: u8) -> u32 {
    let datos = (nivel.bits_formato() << 3) | u32::from(mascara & 7);
    let mut rem = datos;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    ((datos << 10) | (rem & 0x3FF)) ^ 0x5412
}

fn bits_version(version: usize) -> u32 {
    let v = version as u32;
    let mut rem = v;
    for _ in 0..12 {
        rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
    }
    (v << 12) | (rem & 0xFFF)
}

fn bloques(version: usize, nivel: NivelCorreccion) -> (usize, usize, usize, usize, usize) {
    TABLA_BLOQUES[version - 1][nivel.indice()]
}

fn codewords_datos(version: usize, nivel: NivelCorreccion) -> usize {
    let (_, b1, d1, b2, d2) = bloques(version, nivel);
    b1 * d1 + b2 * d2
}

fn bits_conteo_byte(version: usize) -> usize {
    if version <= 9 {
        8
    } else {
        16
    }
}

fn cabe(version: usize, nivel: NivelCorreccion, len: usize) -> bool {
    let cc = bits_conteo_byte(version);
    if len >= (1usize << cc) {
        return false;
    }
    4 + cc + 8 * len <= codewords_datos(version, nivel) * 8
}

struct Bits(Vec<bool>);

impl Bits {
    fn poner(&mut self, valor: u32, n: usize) {
        for i in (0..n).rev() {
            self.0.push((valor >> i) & 1 == 1);
        }
    }
}

fn codificar_datos(datos: &[u8], version: usize, nivel: NivelCorreccion) -> Vec<u8> {
    let capacidad_bits = codewords_datos(version, nivel) * 8;
    let mut b = Bits(Vec::with_capacity(capacidad_bits));
    b.poner(0b0100, 4);
    b.poner(datos.len() as u32, bits_conteo_byte(version));
    for &x in datos {
        b.poner(u32::from(x), 8);
    }

    let term = (capacidad_bits - b.0.len()).min(4);
    b.poner(0, term);
    let pad = (8 - b.0.len() % 8) % 8;
    b.poner(0, pad);
    let mut out: Vec<u8> = b
        .0
        .chunks(8)
        .map(|c| c.iter().fold(0u8, |acc, &bit| (acc << 1) | u8::from(bit)))
        .collect();
    let mut alterno = [0xECu8, 0x11u8].iter().cycle();
    while out.len() < capacidad_bits / 8 {
        out.push(*alterno.next().unwrap_or(&0xEC));
    }
    out
}

fn agregar_ec_e_intercalar(datos: &[u8], version: usize, nivel: NivelCorreccion) -> Vec<u8> {
    let (ec, b1, d1, b2, d2) = bloques(version, nivel);
    let divisor = rs_divisor(ec);
    let mut bloques_datos: Vec<&[u8]> = Vec::with_capacity(b1 + b2);
    let mut pos = 0;
    for i in 0..(b1 + b2) {
        let n = if i < b1 { d1 } else { d2 };
        bloques_datos.push(&datos[pos..pos + n]);
        pos += n;
    }
    let bloques_ec: Vec<Vec<u8>> = bloques_datos.iter().map(|b| rs_resto(b, &divisor)).collect();
    let max_d = d1.max(d2);
    let mut out = Vec::with_capacity(TOTAL_CODEWORDS[version - 1]);
    for i in 0..max_d {
        for b in &bloques_datos {
            if i < b.len() {
                out.push(b[i]);
            }
        }
    }
    for i in 0..ec {
        for b in &bloques_ec {
            out.push(b[i]);
        }
    }
    out
}

struct Matriz {
    n: usize,
    m: Vec<Vec<bool>>,
    funcion: Vec<Vec<bool>>,
}

impl Matriz {
    fn nueva(version: usize) -> Self {
        let n = 17 + 4 * version;
        Self { n, m: vec![vec![false; n]; n], funcion: vec![vec![false; n]; n] }
    }

    fn fijar(&mut self, x: usize, y: usize, oscuro: bool) {
        self.m[y][x] = oscuro;
        self.funcion[y][x] = true;
    }

    fn patrones_funcion(&mut self, version: usize) {
        let n = self.n;

        for i in 0..n {
            self.fijar(6, i, i % 2 == 0);
            self.fijar(i, 6, i % 2 == 0);
        }

        for (cx, cy) in [(3usize, 3usize), (n - 4, 3), (3, n - 4)] {
            for dy in -4i32..=4 {
                for dx in -4i32..=4 {
                    let x = cx as i32 + dx;
                    let y = cy as i32 + dy;
                    if x >= 0 && y >= 0 && (x as usize) < n && (y as usize) < n {
                        let d = dx.abs().max(dy.abs());
                        self.fijar(x as usize, y as usize, d != 2 && d != 4);
                    }
                }
            }
        }

        let pos = ALINEAMIENTO[version - 1];
        let k = pos.len();
        for i in 0..k {
            for j in 0..k {
                if (i == 0 && j == 0) || (i == 0 && j == k - 1) || (i == k - 1 && j == 0) {
                    continue;
                }
                for dy in -2i32..=2 {
                    for dx in -2i32..=2 {
                        let d = dx.abs().max(dy.abs());
                        self.fijar(
                            (pos[i] as i32 + dx) as usize,
                            (pos[j] as i32 + dy) as usize,
                            d != 1,
                        );
                    }
                }
            }
        }

        self.dibujar_formato(NivelCorreccion::M, 0);

        if version >= 7 {
            let bits = bits_version(version);
            for i in 0..18 {
                let bit = (bits >> i) & 1 == 1;
                let a = n - 11 + i % 3;
                let b = i / 3;
                self.fijar(a, b, bit);
                self.fijar(b, a, bit);
            }
        }
    }

    fn dibujar_formato(&mut self, nivel: NivelCorreccion, mascara: u8) {
        let n = self.n;
        let bits = bits_formato(nivel, mascara);
        let bit = |i: usize| (bits >> i) & 1 == 1;

        for i in 0..=5 {
            self.fijar(8, i, bit(i));
        }
        self.fijar(8, 7, bit(6));
        self.fijar(8, 8, bit(7));
        self.fijar(7, 8, bit(8));
        for i in 9..15 {
            self.fijar(14 - i, 8, bit(i));
        }

        for i in 0..8 {
            self.fijar(n - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.fijar(8, n - 15 + i, bit(i));
        }

        self.fijar(8, n - 8, true);
    }

    fn colocar_codewords(&mut self, datos: &[u8]) {
        let n = self.n;
        let total_bits = datos.len() * 8;
        let mut i = 0usize;
        let mut derecha = n as i32 - 1;
        while derecha >= 1 {
            if derecha == 6 {
                derecha = 5;
            }
            let ascendente = ((derecha + 1) & 2) == 0;
            for vert in 0..n {
                for j in 0..2 {
                    let x = (derecha - j) as usize;
                    let y = if ascendente { n - 1 - vert } else { vert };
                    if !self.funcion[y][x] && i < total_bits {
                        self.m[y][x] = (datos[i >> 3] >> (7 - (i & 7))) & 1 == 1;
                        i += 1;
                    }

                }
            }
            derecha -= 2;
        }
    }

    fn aplicar_mascara(&mut self, mascara: u8) {
        let n = self.n;
        for y in 0..n {
            for x in 0..n {
                if self.funcion[y][x] {
                    continue;
                }
                let invertir = match mascara {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => (x * y) % 2 + (x * y) % 3 == 0,
                    6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
                    _ => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
                };
                if invertir {
                    self.m[y][x] = !self.m[y][x];
                }
            }
        }
    }

    fn penalizacion(&self) -> u32 {
        let n = self.n;
        let m = &self.m;
        let mut p = 0u32;
        let celda = |fila: bool, a: usize, b: usize| if fila { m[a][b] } else { m[b][a] };

        const P3A: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
        const P3B: [bool; 11] = [false, false, false, false, true, false, true, true, true, false, true];
        for fila in [true, false] {
            for a in 0..n {
                let mut corrida = 1u32;
                for b in 1..n {
                    if celda(fila, a, b) == celda(fila, a, b - 1) {
                        corrida += 1;
                    } else {
                        if corrida >= 5 {
                            p += 3 + (corrida - 5);
                        }
                        corrida = 1;
                    }
                }
                if corrida >= 5 {
                    p += 3 + (corrida - 5);
                }
                if n >= 11 {
                    for b in 0..=(n - 11) {
                        let coincide = |pat: &[bool; 11]| (0..11).all(|k| celda(fila, a, b + k) == pat[k]);
                        if coincide(&P3A) {
                            p += 40;
                        }
                        if coincide(&P3B) {
                            p += 40;
                        }
                    }
                }
            }
        }

        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let c = m[y][x];
                if c == m[y][x + 1] && c == m[y + 1][x] && c == m[y + 1][x + 1] {
                    p += 3;
                }
            }
        }

        let total = (n * n) as i64;
        let oscuros = m.iter().flatten().filter(|&&b| b).count() as i64;
        let k = ((oscuros * 20 - total * 10).abs() + total - 1) / total - 1;
        p += (k.max(0) as u32) * 10;
        p
    }
}

fn validar_texto(texto: &str) -> Result<(), String> {
    if texto.is_empty() {
        return Err("El texto del QR está vacío".into());
    }
    if texto.len() > MAX_TEXTO_QR {
        return Err(format!("El texto del QR excede {MAX_TEXTO_QR} bytes ({})", texto.len()));
    }
    Ok(())
}

fn version_minima(len: usize, nivel: NivelCorreccion) -> Option<usize> {
    (1..=VERSION_MAX).find(|&v| cabe(v, nivel, len))
}

fn elegir_version_y_nivel(len: usize) -> Result<(usize, NivelCorreccion), String> {
    for nivel in [NivelCorreccion::Q, NivelCorreccion::M, NivelCorreccion::L] {
        if let Some(v) = version_minima(len, nivel) {
            let nivel_final = if cabe(v, NivelCorreccion::H, len) { NivelCorreccion::H } else { nivel };
            return Ok((v, nivel_final));
        }
    }
    Err(format!("El texto ({len} bytes) no cabe en un QR versión 1..=10"))
}

fn construir(datos: &[u8], version: usize, nivel: NivelCorreccion) -> Vec<Vec<bool>> {
    let cw_datos = codificar_datos(datos, version, nivel);
    let todos = agregar_ec_e_intercalar(&cw_datos, version, nivel);
    let mut mat = Matriz::nueva(version);
    mat.patrones_funcion(version);
    mat.colocar_codewords(&todos);
    let mut mejor = 0u8;
    let mut mejor_p = u32::MAX;
    for mascara in 0..8u8 {
        mat.aplicar_mascara(mascara);
        mat.dibujar_formato(nivel, mascara);
        let p = mat.penalizacion();
        if p < mejor_p {
            mejor_p = p;
            mejor = mascara;
        }
        mat.aplicar_mascara(mascara);
    }
    mat.aplicar_mascara(mejor);
    mat.dibujar_formato(nivel, mejor);
    mat.m
}

pub fn matriz_qr_con_nivel(texto: &str, nivel: NivelCorreccion) -> Result<(usize, Vec<Vec<bool>>), String> {
    validar_texto(texto)?;
    let len = texto.len();
    let version = version_minima(len, nivel)
        .ok_or_else(|| format!("El texto ({len} bytes) no cabe en un QR versión 1..=10 con nivel {nivel:?}"))?;
    Ok((version, construir(texto.as_bytes(), version, nivel)))
}

pub fn matriz_qr(texto: &str) -> Result<(usize, Vec<Vec<bool>>), String> {
    validar_texto(texto)?;
    let (version, nivel) = elegir_version_y_nivel(texto.len())?;
    Ok((version, construir(texto.as_bytes(), version, nivel)))
}

fn matriz_a_svg(m: &[Vec<bool>]) -> String {
    let n = m.len();
    let total = n + 2 * ZONA_SILENCIOSA;
    let mut path = String::with_capacity(n * n * 4);
    for (y, fila) in m.iter().enumerate() {
        let mut x = 0;
        while x < n {
            if fila[x] {
                let ini = x;
                while x < n && fila[x] {
                    x += 1;
                }
                let largo = x - ini;
                path.push_str(&format!(
                    "M{} {}h{}v1h-{}z",
                    ini + ZONA_SILENCIOSA,
                    y + ZONA_SILENCIOSA,
                    largo,
                    largo
                ));
            } else {
                x += 1;
            }
        }
    }
    format!(
        "<svg class=\"auth-kit-qr-svg\" xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" \
         width=\"{px}\" height=\"{px}\" shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"Código QR\">\
         <rect width=\"{total}\" height=\"{total}\" fill=\"#ffffff\"/>\
         <path fill=\"#000000\" d=\"{path}\"/></svg>",
        px = total * 8
    )
}

pub fn generar_qr_svg(texto: &str) -> Result<String, String> {
    let (_, m) = matriz_qr(texto)?;
    Ok(matriz_a_svg(&m))
}

pub fn generar_qr_svg_con_nivel(texto: &str, nivel: NivelCorreccion) -> Result<String, String> {
    let (_, m) = matriz_qr_con_nivel(texto, nivel)?;
    Ok(matriz_a_svg(&m))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIT: &str = "INDV-ABCD-EFGH-JKLM-NPQR-STUV-WXYZ-2345-6789-ABCD-EFGH-JKLM";

    #[test]
    fn tabla_bloques_coincide_con_total_de_codewords_iso() {
        for v in 1..=VERSION_MAX {
            for nivel in [NivelCorreccion::L, NivelCorreccion::M, NivelCorreccion::Q, NivelCorreccion::H] {
                let (ec, b1, d1, b2, d2) = bloques(v, nivel);
                assert_eq!(b1 * (d1 + ec) + b2 * (d2 + ec), TOTAL_CODEWORDS[v - 1], "v{v} {nivel:?}");
                if b2 > 0 {
                    assert_eq!(d2, d1 + 1, "grupo 2 lleva un codeword más (v{v} {nivel:?})");
                }
            }
        }
    }

    #[test]
    fn tablas_gf256_exp_log_con_polinomio_0x11d() {
        assert_eq!(GF.exp[0], 1);
        assert_eq!(GF.exp[1], 2);
        assert_eq!(GF.exp[7], 128);
        assert_eq!(GF.exp[8], 29);
        assert_eq!(GF.exp[25], 3);
        assert_eq!(GF.exp[255], 1);
        assert_eq!(GF.log[1], 0);
        assert_eq!(GF.log[2], 1);
        assert_eq!(GF.log[29], 8);
        for a in 1..=255u16 {
            assert_eq!(GF.exp[GF.log[a as usize] as usize], a as u8);
        }
        assert_eq!(gf_mul(0, 7), 0);
        assert_eq!(gf_mul(2, 128), 29);
        assert_eq!(gf_mul(3, 7), 9);
    }

    #[test]
    fn generador_rs_grado_10_coincide_con_iso() {
        let esperado = [251u8, 67, 46, 61, 118, 70, 64, 94, 32, 45];
        let d = rs_divisor(10);
        let exps: Vec<u8> = d.iter().map(|&c| GF.log[c as usize]).collect();
        assert_eq!(exps, esperado);
    }

    #[test]
    fn reed_solomon_vector_conocido_hello_world_1m() {
        let datos = [32u8, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17];
        let ec = rs_resto(&datos, &rs_divisor(10));
        assert_eq!(ec, vec![196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
    }

    #[test]
    fn cadenas_de_formato_bch_15_5() {
        assert_eq!(format!("{:015b}", bits_formato(NivelCorreccion::M, 0)), "101010000010010");
        assert_eq!(format!("{:015b}", bits_formato(NivelCorreccion::L, 4)), "110011000101111");
        assert_eq!(format!("{:015b}", bits_formato(NivelCorreccion::H, 7)), "000100000111011");
        assert_eq!(format!("{:015b}", bits_formato(NivelCorreccion::Q, 0)), "011010101011111");
    }

    #[test]
    fn cadenas_de_version_bch_18_6() {
        assert_eq!(format!("{:018b}", bits_version(7)), "000111110010010100");
        assert_eq!(format!("{:018b}", bits_version(8)), "001000010110111100");
        assert_eq!(format!("{:018b}", bits_version(10)), "001010010011010011");
    }

    #[test]
    fn codificacion_byte_y_relleno_ec_11() {
        let cw = codificar_datos(b"A", 1, NivelCorreccion::M);
        assert_eq!(cw.len(), 16);

        assert_eq!(&cw[..3], &[0x40, 0x14, 0x10]);
        assert_eq!(&cw[3..7], &[0xEC, 0x11, 0xEC, 0x11]);
    }

    #[test]
    fn seleccion_de_version_por_longitud() {
        assert_eq!(KIT.len(), 59);
        assert_eq!(version_minima(KIT.len(), NivelCorreccion::M), Some(4));
        assert_eq!(version_minima(KIT.len(), NivelCorreccion::Q), Some(5));
        let (v, nivel) = elegir_version_y_nivel(KIT.len()).unwrap();
        assert_eq!(v, 5);
        assert!(matches!(nivel, NivelCorreccion::Q | NivelCorreccion::H));
        assert_eq!(elegir_version_y_nivel(1).unwrap().0, 1);

        assert!(cabe(10, NivelCorreccion::L, 271));
        assert!(!cabe(10, NivelCorreccion::L, 272));

        assert!(elegir_version_y_nivel(272).is_ok());
        assert_eq!(version_minima(512, NivelCorreccion::M), Some(18));
        assert_eq!(version_minima(512, NivelCorreccion::L), Some(15));
        assert_eq!(version_minima(512, NivelCorreccion::Q), None, "Q exigiría v21");
        let (v, nivel) = elegir_version_y_nivel(512).unwrap();
        assert_eq!((v, nivel), (18, NivelCorreccion::M), "nivel más alto que cabe en v1..=v20");
    }

    #[test]
    fn tamano_y_patrones_de_funcion_en_su_lugar() {
        for (texto, esperado_min) in [("x", 1usize), (KIT, 5), (&"z".repeat(150)[..], 7), (&"w".repeat(250)[..], 10)] {
            let (v, m) = matriz_qr(texto).unwrap();
            assert!(v >= esperado_min);
            let n = 17 + 4 * v;
            assert_eq!(m.len(), n);
            assert!(m.iter().all(|f| f.len() == n));

            for (cx, cy) in [(3usize, 3usize), (n - 4, 3), (3, n - 4)] {
                assert!(m[cy - 3][cx - 3] && m[cy + 3][cx + 3]);
                assert!(!m[cy - 2][cx - 2] && !m[cy + 2][cx]);
                assert!(m[cy][cx] && m[cy - 1][cx + 1]);
            }
            assert!(!m[7][7] && !m[7][n - 8] && !m[n - 8][7]);

            for i in 8..n - 8 {
                assert_eq!(m[6][i], i % 2 == 0);
                assert_eq!(m[i][6], i % 2 == 0);
            }

            assert!(m[n - 8][8]);

            if v >= 2 {
                let p = ALINEAMIENTO[v - 1];
                let c = *p.last().unwrap();
                assert!(m[c][c] && !m[c - 1][c] && m[c - 2][c - 2]);
            }

            if v >= 7 {
                let bits = bits_version(v);
                for i in 0..18 {
                    let bit = (bits >> i) & 1 == 1;
                    assert_eq!(m[i / 3][n - 11 + i % 3], bit);
                    assert_eq!(m[n - 11 + i % 3][i / 3], bit);
                }
            }
        }
    }

    #[test]
    fn formato_legible_y_consistente_en_ambas_copias() {
        let (_, m) = matriz_qr(KIT).unwrap();
        let n = m.len();
        let mut c1 = 0u32;
        let mut c2 = 0u32;
        let leer1 = |i: usize| -> bool {
            match i {
                0..=5 => m[i][8],
                6 => m[7][8],
                7 => m[8][8],
                8 => m[8][7],
                _ => m[8][14 - i],
            }
        };
        for i in 0..15 {
            if leer1(i) {
                c1 |= 1 << i;
            }
            let b2 = if i < 8 { m[8][n - 1 - i] } else { m[n - 15 + i][8] };
            if b2 {
                c2 |= 1 << i;
            }
        }
        assert_eq!(c1, c2);
        let valido = (0..8u8)
            .flat_map(|mk| [NivelCorreccion::L, NivelCorreccion::M, NivelCorreccion::Q, NivelCorreccion::H].map(|nv| bits_formato(nv, mk)))
            .any(|f| f == c1);
        assert!(valido, "la cadena de formato leída debe ser una de las 32 válidas");
    }

    #[test]
    fn svg_bien_formado_y_limpio() {
        let svg = generar_qr_svg(KIT).unwrap();
        assert!(svg.starts_with("<svg class=\"auth-kit-qr-svg\""));
        assert!(svg.ends_with("</svg>"));
        assert!(svg.contains("shape-rendering=\"crispEdges\""));
        assert!(svg.contains("viewBox=\"0 0 45 45\""));
        assert_eq!(svg.matches("<path").count(), 1);
        assert_eq!(svg.matches("<rect").count(), 1);
        assert!(!svg.to_ascii_lowercase().contains("<script"));
        assert!(!svg.to_ascii_lowercase().contains(" on"));
        let svg_l = generar_qr_svg_con_nivel("hola", NivelCorreccion::L).unwrap();
        assert!(svg_l.contains("viewBox=\"0 0 29 29\""));
    }

    #[test]
    fn rechaza_vacio_y_mayor_a_512() {
        assert!(generar_qr_svg("").is_err());
        assert!(generar_qr_svg(&"a".repeat(513)).is_err());
        assert!(generar_qr_svg(&"a".repeat(400)).is_ok(), "400 bytes caben (v11..v20)");
        assert!(generar_qr_svg(&"a".repeat(512)).is_ok(), "el tope de 512 bytes del Kit cabe");
        assert!(generar_qr_svg(&"a".repeat(271)).is_ok());
        let e = generar_qr_svg(&"a".repeat(513)).unwrap_err();
        assert!(e.contains("512"), "error claro con el tope: {e}");
    }

    #[test]
    fn determinista() {
        assert_eq!(generar_qr_svg(KIT).unwrap(), generar_qr_svg(KIT).unwrap());
    }

    #[test]
    #[ignore]
    fn volcar_pgm_para_decodificador_externo() {
        let dir = std::env::var("QR_DUMP_DIR").unwrap_or_else(|_| "/tmp/indeev_qr_dump".into());
        let _ = std::fs::create_dir_all(&dir);
        let textos: Vec<String> = vec![
            KIT.to_string(),
            format!("https://indeev.example/sala/abc?{}", "q=1&".repeat(22)),
            "Z".into(),
            "v7-".to_string() + &"a".repeat(120),
            "v8-".to_string() + &"b".repeat(160),
            "v9-".to_string() + &"c".repeat(200),
            "v10-".to_string() + &"d".repeat(260),
            "ñandú €uro ✓".into(),
        ];
        let mut casos: Vec<(String, Option<NivelCorreccion>)> = textos.into_iter().map(|t| (t, None)).collect();
        casos.push((KIT.to_string(), Some(NivelCorreccion::M)));
        casos.push((KIT.to_string(), Some(NivelCorreccion::H)));
        casos.push(("L7-".to_string() + &"e".repeat(137), Some(NivelCorreccion::L)));
        casos.push(("L8-".to_string() + &"f".repeat(167), Some(NivelCorreccion::L)));
        casos.push(("M8-".to_string() + &"g".repeat(130), Some(NivelCorreccion::M)));
        casos.push(("H10-".to_string() + &"h".repeat(110), Some(NivelCorreccion::H)));
        let escala = 8usize;
        for (idx, (t, nivel)) in casos.iter().enumerate() {
            let (v, m) = match nivel {
                Some(nv) => matriz_qr_con_nivel(t, *nv).unwrap(),
                None => matriz_qr(t).unwrap(),
            };
            let n = m.len() + 2 * ZONA_SILENCIOSA;
            let px = n * escala;
            let mut buf = format!("P5\n{px} {px}\n255\n").into_bytes();
            for y in 0..px {
                for x in 0..px {
                    let my = (y / escala) as i64 - ZONA_SILENCIOSA as i64;
                    let mx = (x / escala) as i64 - ZONA_SILENCIOSA as i64;
                    let oscuro = my >= 0 && mx >= 0 && (my as usize) < m.len() && (mx as usize) < m.len() && m[my as usize][mx as usize];
                    buf.push(if oscuro { 0 } else { 255 });
                }
            }
            let tag = nivel.map(|n| format!("{n:?}")).unwrap_or_else(|| "auto".into());
            std::fs::write(format!("{dir}/qr_{idx}_v{v}_{tag}.pgm"), buf).unwrap();
            std::fs::write(format!("{dir}/qr_{idx}_v{v}_{tag}.txt"), t).unwrap();
        }
    }

    fn gf_verificador() -> ([u8; 512], [u8; 256]) {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x: u16 = 1;
        for i in 0..255 {
            exp[i] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11D;
            }
        }
        for i in 255..512 {
            exp[i] = exp[i - 255];
        }
        (exp, log)
    }

    fn mapa_funcion(version: usize) -> Vec<Vec<bool>> {
        let n = 17 + 4 * version;
        let mut f = vec![vec![false; n]; n];
        let marcar = |x0: usize, y0: usize, w: usize, h: usize, f: &mut Vec<Vec<bool>>| {
            for y in y0..(y0 + h).min(n) {
                for x in x0..(x0 + w).min(n) {
                    f[y][x] = true;
                }
            }
        };
        marcar(0, 0, 9, 9, &mut f);
        marcar(n - 8, 0, 8, 9, &mut f);
        marcar(0, n - 8, 9, 8, &mut f);
        marcar(6, 0, 1, n, &mut f);
        marcar(0, 6, n, 1, &mut f);
        let pos = ALINEAMIENTO[version - 1];
        let k = pos.len();
        for i in 0..k {
            for j in 0..k {
                if (i == 0 && j == 0) || (i == 0 && j == k - 1) || (i == k - 1 && j == 0) {
                    continue;
                }
                marcar(pos[i] - 2, pos[j] - 2, 5, 5, &mut f);
            }
        }
        if version >= 7 {
            marcar(n - 11, 0, 3, 6, &mut f);
            marcar(0, n - 11, 6, 3, &mut f);
        }
        f
    }

    fn formato_valido(nivel_bits: u32, mascara: u32) -> u32 {
        let datos = (nivel_bits << 3) | mascara;
        let mut rem = datos;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        ((datos << 10) | (rem & 0x3FF)) ^ 0x5412
    }

    fn decodificar(m: &[Vec<bool>]) -> Result<(usize, NivelCorreccion, Vec<u8>), String> {
        let n = m.len();
        if n < 21 || (n - 17) % 4 != 0 {
            return Err(format!("tamaño inválido {n}"));
        }
        let version = (n - 17) / 4;
        let px = |x: usize, y: usize| m[y][x];

        let mut leido = 0u32;
        for i in 0..=5 {
            leido |= u32::from(px(8, i)) << i;
        }
        leido |= u32::from(px(8, 7)) << 6;
        leido |= u32::from(px(8, 8)) << 7;
        leido |= u32::from(px(7, 8)) << 8;
        for i in 9..15 {
            leido |= u32::from(px(14 - i, 8)) << i;
        }
        let mut copia2 = 0u32;
        for i in 0..8 {
            copia2 |= u32::from(px(n - 1 - i, 8)) << i;
        }
        for i in 8..15 {
            copia2 |= u32::from(px(8, n - 15 + i)) << i;
        }
        if leido != copia2 {
            return Err("las dos copias del formato difieren".into());
        }
        let (mut mejor, mut dist) = ((0u32, 0u32), u32::MAX);
        for nb in 0..4u32 {
            for mk in 0..8u32 {
                let d = (formato_valido(nb, mk) ^ leido).count_ones();
                if d < dist {
                    dist = d;
                    mejor = (nb, mk);
                }
            }
        }
        if dist != 0 {
            return Err(format!("formato con {dist} errores"));
        }
        let nivel = match mejor.0 {
            0b01 => NivelCorreccion::L,
            0b00 => NivelCorreccion::M,
            0b11 => NivelCorreccion::Q,
            _ => NivelCorreccion::H,
        };
        let mascara = mejor.1;

        let func = mapa_funcion(version);
        let invertir = |x: usize, y: usize| match mascara {
            0 => (x + y) % 2 == 0,
            1 => y % 2 == 0,
            2 => x % 3 == 0,
            3 => (x + y) % 3 == 0,
            4 => (x / 3 + y / 2) % 2 == 0,
            5 => (x * y) % 2 + (x * y) % 3 == 0,
            6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
            _ => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
        };
        let total = TOTAL_CODEWORDS[version - 1];
        let mut bits = Vec::with_capacity(total * 8);
        let mut col = n as i32 - 1;
        let mut arriba = true;
        while col > 0 {
            if col == 6 {
                col -= 1;
            }
            for k in 0..n {
                let y = if arriba { n - 1 - k } else { k };
                for dx in 0..2 {
                    let x = (col - dx) as usize;
                    if !func[y][x] {
                        bits.push(m[y][x] ^ invertir(x, y));
                    }
                }
            }
            arriba = !arriba;
            col -= 2;
        }
        let cws: Vec<u8> = bits
            .chunks(8)
            .take(total)
            .map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b)))
            .collect();
        if cws.len() != total {
            return Err("faltan codewords".into());
        }

        let (ec, b1, d1, b2, d2) = TABLA_BLOQUES[version - 1][nivel.indice()];
        let nb = b1 + b2;
        let largos: Vec<usize> = (0..nb).map(|i| if i < b1 { d1 } else { d2 }).collect();
        let mut bloques: Vec<Vec<u8>> = vec![Vec::new(); nb];
        let mut idx = 0;
        for i in 0..d1.max(d2) {
            for b in 0..nb {
                if i < largos[b] {
                    bloques[b].push(cws[idx]);
                    idx += 1;
                }
            }
        }
        for _ in 0..ec {
            for b in bloques.iter_mut() {
                b.push(cws[idx]);
                idx += 1;
            }
        }
        let (exp, log) = gf_verificador();
        let mul = |a: u8, b: u8| if a == 0 || b == 0 { 0 } else { exp[log[a as usize] as usize + log[b as usize] as usize] };
        for (bi, b) in bloques.iter().enumerate() {
            for i in 0..ec {
                let alfa = exp[i];
                let s = b.iter().fold(0u8, |acc, &c| mul(acc, alfa) ^ c);
                if s != 0 {
                    return Err(format!("síndrome S{i} != 0 en bloque {bi}"));
                }
            }
        }

        let datos: Vec<u8> = bloques.iter().zip(&largos).flat_map(|(b, &l)| b[..l].to_vec()).collect();
        let bits_d: Vec<bool> = datos.iter().flat_map(|&byte| (0..8).rev().map(move |i| (byte >> i) & 1 == 1)).collect();
        let leer = |desde: usize, n: usize| bits_d[desde..desde + n].iter().fold(0usize, |a, &b| (a << 1) | usize::from(b));
        if leer(0, 4) != 0b0100 {
            return Err("modo distinto de Byte".into());
        }
        let ancho = if version <= 9 { 8 } else { 16 };
        let len = leer(4, ancho);
        let ini = 4 + ancho;
        Ok((version, nivel, (0..len).map(|i| leer(ini + 8 * i, 8) as u8).collect()))
    }

    #[test]
    fn kit_de_recuperacion_de_hasta_512_bytes_decodifica_y_no_se_registra() {
        let _ = crate::motor::bitacora::tomar_captura_seguridad_detalle_test();
        let _ = crate::motor::bitacora::tomar_captura_seguridad_test();

        let mut x: u32 = 0x1234_5678;
        let mut gen = |n: usize| -> String {
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    char::from(b'!' + ((x >> 16) % 94) as u8)
                })
                .collect()
        };
        for n in [1usize, 59, 271, 272, 333, 420, 511, 512] {
            let kit = gen(n);
            let svg = generar_qr_svg(&kit).unwrap_or_else(|e| panic!("{n} bytes: {e}"));
            assert!(svg.starts_with("<svg"));
            if n >= 59 {
                assert!(!svg.contains(&kit), "el SVG no incrusta el texto");
            }
            let (v, m) = matriz_qr(&kit).unwrap();
            let (vd, _nivel, payload) = decodificar(&m).unwrap_or_else(|e| panic!("{n} bytes v{v}: {e}"));
            assert_eq!(vd, v);
            assert_eq!(payload, kit.as_bytes(), "{n} bytes byte a byte");
        }
        let secreto = format!("INDV-SECRETO-{}", gen(400));
        let _ = generar_qr_svg(&secreto).unwrap();
        let demasiado = format!("{secreto}{}", gen(200));
        let e = generar_qr_svg(&demasiado).unwrap_err();
        assert!(!e.contains("SECRETO"), "el error jamás repite el texto: {e}");
        let det = crate::motor::bitacora::tomar_captura_seguridad_detalle_test();
        assert!(!format!("{det:?}").contains("SECRETO"), "nada del texto del QR llega a la bitácora");
        assert!(crate::motor::bitacora::tomar_captura_seguridad_test().is_empty());
    }

    #[test]
    fn decodificador_puro_verifica_sindrome_rs_cero_y_payload_byte_a_byte() {
        let kit = "INDV-ABCD-EFGH-JKLM-NPQR-STUV-WXYZ-2345-6789-ABCD-EFGH-JKLM";
        let (v, m) = matriz_qr(kit).unwrap();
        let (vd, _nivel, payload) = decodificar(&m).expect("decodifica el kit");
        assert_eq!(vd, v);
        assert_eq!(payload, kit.as_bytes(), "payload INDV exacto byte a byte");

        let casos: Vec<(String, NivelCorreccion)> = vec![
            (kit.into(), NivelCorreccion::L),
            (kit.into(), NivelCorreccion::M),
            (kit.into(), NivelCorreccion::Q),
            (kit.into(), NivelCorreccion::H),
            ("Z".into(), NivelCorreccion::H),
            ("ñandú €uro ✓".into(), NivelCorreccion::M),
            ("x".repeat(140), NivelCorreccion::L),
            ("y".repeat(133), NivelCorreccion::M),
            ("w".repeat(114), NivelCorreccion::H),
            ("z".repeat(271), NivelCorreccion::L),

            ("k".repeat(300), NivelCorreccion::L),
            ("m".repeat(250), NivelCorreccion::M),
            ("q".repeat(200), NivelCorreccion::Q),
            ("h".repeat(150), NivelCorreccion::H),
            ("r".repeat(512), NivelCorreccion::L),
            ("s".repeat(512), NivelCorreccion::M),
        ];
        let mut versiones = std::collections::BTreeSet::new();
        for (texto, nivel) in casos {
            let (v, m) = matriz_qr_con_nivel(&texto, nivel).unwrap();
            let (vd, nd, payload) = decodificar(&m).unwrap_or_else(|e| panic!("v{v}-{nivel:?}: {e}"));
            assert_eq!((vd, nd), (v, nivel));
            assert_eq!(payload, texto.as_bytes(), "v{v}-{nivel:?}");
            versiones.insert(v);
        }
        assert!(versiones.iter().any(|&v| v >= 7) && versiones.contains(&10), "cubre v7+ y v10: {versiones:?}");
        assert!(versiones.contains(&15) && versiones.contains(&18), "cubre v15-L y v18-M con 512 bytes: {versiones:?}");

        let (v, mut m) = matriz_qr_con_nivel(kit, NivelCorreccion::M).unwrap();
        let func = mapa_funcion(v);
        let n = m.len();
        let (x, y) = (n - 1, n - 1);
        assert!(!func[y][x]);
        m[y][x] = !m[y][x];
        assert!(decodificar(&m).unwrap_err().contains("síndrome"));
    }
}
