//! Pure-Rust cryptographic primitives for Bedrock login authentication:
//! NIST P-384 field/scalar arithmetic, Jacobian curve operations, ECDSA
//! (ES384) sign/verify, ECDH, DER SubjectPublicKeyInfo parsing for P-384
//! keys, AES-256 block encryption/CTR keystream, MD5 (XUID -> v3 UUID) and
//! OS randomness. No external crypto crate is added; SHA-2 comes from the
//! existing direct `sha2` dependency (used by `auth.rs`).
//!
//! Everything here is fail-closed: malformed encodings, off-curve points,
//! zero scalars and invalid signature components return `None`/`false`.

use std::io::Read;

pub const LIMBS: usize = 6;
pub type U384 = [u64; LIMBS];

pub const ZERO: U384 = [0; LIMBS];
pub const ONE: U384 = [1, 0, 0, 0, 0, 0];

/// P-384 base field prime:
/// 2^384 - 2^128 - 2^96 + 2^32 - 1
pub const P: U384 = [
    0x0000_0000_ffff_ffff,
    0xffff_ffff_0000_0000,
    0xffff_ffff_ffff_fffe,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_ffff_ffff,
];
const P_N0: u64 = 0x0000_0001_0000_0001;
const P_R2: U384 = [
    0xffff_fffe_0000_0001,
    0x0000_0002_0000_0000,
    0xffff_fffe_0000_0000,
    0x0000_0002_0000_0000,
    0x0000_0000_0000_0001,
    0x0000_0000_0000_0000,
];

/// P-384 group order.
pub const N: U384 = [
    0xecec_196a_ccc5_2973,
    0x581a_0db2_48b0_a77a,
    0xc763_4d81_f437_2ddf,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_ffff_ffff,
];
const N_N0: u64 = 0x6ed4_6089_e88f_dc45;
const N_R2: U384 = [
    0x2d31_9b24_19b4_09a9,
    0xff3d_81e5_df1a_a419,
    0xbc3e_483a_fcb8_2947,
    0xd40d_4917_4aab_1cc5,
    0x3fb0_5b7a_2826_6895,
    0x0c84_ee01_2b39_bf21,
];

const CURVE_B_MONT: U384 = [
    0x0811_8871_9d41_2dcc,
    0xf729_add8_7a4c_32ec,
    0x77f2_209b_1920_022e,
    0xe337_4bee_9493_8ae2,
    0xb62b_21f4_1f02_2094,
    0xcd08_114b_604f_bff9,
];
const GX_MONT: U384 = [
    0x3dd0_7566_49c0_b528,
    0x20e3_78e2_a0d6_ce38,
    0x879c_3afc_541b_4d6e,
    0x6454_8684_59a3_0eff,
    0x812f_f723_614e_de2b,
    0x4d3a_adc2_299e_1513,
];
const GY_MONT: U384 = [
    0x2304_3dad_4b03_a4fe,
    0xa1bf_a8bf_7bb4_a9ac,
    0x8bad_e756_2e83_b050,
    0xc6c3_5219_68f4_ffd9,
    0xdd80_0226_3969_a840,
    0x2b78_abc2_5a15_c5e9,
];

pub fn is_zero(a: &U384) -> bool {
    *a == ZERO
}

pub fn add_limbs(a: &U384, b: &U384) -> (U384, bool) {
    let mut r = [0u64; LIMBS];
    let mut carry = 0u128;
    for i in 0..LIMBS {
        let s = a[i] as u128 + b[i] as u128 + carry;
        r[i] = s as u64;
        carry = s >> 64;
    }
    (r, carry != 0)
}

pub fn sub_limbs(a: &U384, b: &U384) -> (U384, bool) {
    let mut r = [0u64; LIMBS];
    let mut borrow = false;
    for i in 0..LIMBS {
        let (d1, b1) = a[i].overflowing_sub(b[i]);
        let (d2, b2) = d1.overflowing_sub(borrow as u64);
        r[i] = d2;
        borrow = b1 || b2;
    }
    (r, borrow)
}

pub fn cmp_limbs(a: &U384, b: &U384) -> core::cmp::Ordering {
    for i in (0..LIMBS).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    core::cmp::Ordering::Equal
}

pub fn from_be48(bytes: &[u8; 48]) -> U384 {
    let mut out = [0u64; LIMBS];
    for i in 0..LIMBS {
        let start = 40 - i * 8;
        out[i] = u64::from_be_bytes([
            bytes[start],
            bytes[start + 1],
            bytes[start + 2],
            bytes[start + 3],
            bytes[start + 4],
            bytes[start + 5],
            bytes[start + 6],
            bytes[start + 7],
        ]);
    }
    out
}

pub fn to_be48(v: &U384) -> [u8; 48] {
    let mut out = [0u8; 48];
    for i in 0..LIMBS {
        let start = 40 - i * 8;
        out[start..start + 8].copy_from_slice(&v[i].to_be_bytes());
    }
    out
}

/// Big-endian bytes of at most 48 bytes, left-padded with zeroes.
pub fn from_be_padded(bytes: &[u8]) -> Option<U384> {
    if bytes.len() > 48 {
        return None;
    }
    let mut padded = [0u8; 48];
    padded[48 - bytes.len()..].copy_from_slice(bytes);
    Some(from_be48(&padded))
}

#[derive(Clone, Copy)]
pub struct Modulus {
    pub m: U384,
    n0: u64,
    r2: U384,
}

impl Modulus {
    pub const fn p() -> Self {
        Self { m: P, n0: P_N0, r2: P_R2 }
    }

    pub const fn n() -> Self {
        Self { m: N, n0: N_N0, r2: N_R2 }
    }

    pub fn reduce_once(&self, a: &U384) -> U384 {
        if cmp_limbs(a, &self.m) != core::cmp::Ordering::Less {
            sub_limbs(a, &self.m).0
        } else {
            *a
        }
    }

    pub fn add(&self, a: &U384, b: &U384) -> U384 {
        let (s, carry) = add_limbs(a, b);
        if carry || cmp_limbs(&s, &self.m) != core::cmp::Ordering::Less {
            sub_limbs(&s, &self.m).0
        } else {
            s
        }
    }

    pub fn sub(&self, a: &U384, b: &U384) -> U384 {
        let (d, borrow) = sub_limbs(a, b);
        if borrow {
            add_limbs(&d, &self.m).0
        } else {
            d
        }
    }

    pub fn neg(&self, a: &U384) -> U384 {
        if is_zero(a) {
            *a
        } else {
            sub_limbs(&self.m, a).0
        }
    }

    /// Montgomery product `a * b * R^-1 mod m` (CIOS).
    pub fn mont_mul(&self, a: &U384, b: &U384) -> U384 {
        let mut t = [0u64; 8];
        for i in 0..LIMBS {
            let ai = a[i] as u128;
            let mut carry: u128 = 0;
            for j in 0..LIMBS {
                let v = t[j] as u128 + ai * b[j] as u128 + carry;
                t[j] = v as u64;
                carry = v >> 64;
            }
            let v = t[LIMBS] as u128 + carry;
            t[LIMBS] = v as u64;
            t[LIMBS + 1] = (v >> 64) as u64;

            let mf = t[0].wrapping_mul(self.n0);
            let mf128 = mf as u128;
            let v = t[0] as u128 + mf128 * self.m[0] as u128;
            let mut carry2 = v >> 64;
            for j in 1..LIMBS {
                let v = t[j] as u128 + mf128 * self.m[j] as u128 + carry2;
                t[j - 1] = v as u64;
                carry2 = v >> 64;
            }
            let v = t[LIMBS] as u128 + carry2;
            t[LIMBS - 1] = v as u64;
            let carry3 = (v >> 64) as u64;
            t[LIMBS] = t[LIMBS + 1].wrapping_add(carry3);
            t[LIMBS + 1] = 0;
        }
        let mut r = [t[0], t[1], t[2], t[3], t[4], t[5]];
        if t[LIMBS] != 0 || cmp_limbs(&r, &self.m) != core::cmp::Ordering::Less {
            r = sub_limbs(&r, &self.m).0;
        }
        r
    }

    pub fn to_mont(&self, a: &U384) -> U384 {
        let reduced = self.reduce_once(a);
        self.mont_mul(&reduced, &self.r2)
    }

    pub fn from_mont(&self, a: &U384) -> U384 {
        self.mont_mul(a, &ONE)
    }

    pub fn mul(&self, a: &U384, b: &U384) -> U384 {
        let am = self.to_mont(a);
        let bm = self.to_mont(b);
        self.from_mont(&self.mont_mul(&am, &bm))
    }

    fn exponent_from_mont(&self, base_mont: &U384, exp: &U384) -> U384 {
        let mut result = self.to_mont(&ONE);
        for bit in (0..384).rev() {
            result = self.mont_mul(&result, &result);
            if (exp[bit / 64] >> (bit % 64)) & 1 == 1 {
                result = self.mont_mul(&result, base_mont);
            }
        }
        result
    }

    /// Multiplicative inverse in normal form (`None` for zero).
    pub fn inv(&self, a: &U384) -> Option<U384> {
        let reduced = self.reduce_once(a);
        if is_zero(&reduced) {
            return None;
        }
        let exp = sub_limbs(&self.m, &[2, 0, 0, 0, 0, 0]).0;
        let am = self.to_mont(&reduced);
        Some(self.from_mont(&self.exponent_from_mont(&am, &exp)))
    }

    /// Multiplicative inverse of a Montgomery-domain value, in Montgomery form.
    fn inv_mont(&self, a_mont: &U384) -> Option<U384> {
        if is_zero(a_mont) {
            return None;
        }
        let exp = sub_limbs(&self.m, &[2, 0, 0, 0, 0, 0]).0;
        Some(self.exponent_from_mont(a_mont, &exp))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fe(U384);

fn fp() -> Modulus {
    Modulus::p()
}

fn fe_zero() -> Fe {
    Fe(ZERO)
}

fn fe_from_normal(a: &U384) -> Fe {
    let p = fp();
    let reduced = p.reduce_once(a);
    Fe(p.to_mont(&reduced))
}

fn fe_to_normal(a: Fe) -> U384 {
    fp().from_mont(&a.0)
}

fn fe_add(a: Fe, b: Fe) -> Fe {
    Fe(fp().add(&a.0, &b.0))
}

fn fe_sub(a: Fe, b: Fe) -> Fe {
    Fe(fp().sub(&a.0, &b.0))
}

fn fe_neg(a: Fe) -> Fe {
    Fe(fp().neg(&a.0))
}

fn fe_mul(a: Fe, b: Fe) -> Fe {
    Fe(fp().mont_mul(&a.0, &b.0))
}

fn fe_sqr(a: Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_inv(a: Fe) -> Option<Fe> {
    fp().inv_mont(&a.0).map(Fe)
}

fn fe_is_zero(a: Fe) -> bool {
    is_zero(&a.0)
}

fn fe_one_mont() -> Fe {
    Fe(fp().to_mont(&ONE))
}

fn curve_b_mont() -> Fe {
    Fe(CURVE_B_MONT)
}

fn generator() -> JacPoint {
    JacPoint {
        x: Fe(GX_MONT),
        y: Fe(GY_MONT),
        z: fe_one_mont(),
    }
}

#[derive(Clone, Copy, Debug)]
struct JacPoint {
    x: Fe,
    y: Fe,
    z: Fe,
}

impl JacPoint {
    fn infinity() -> Self {
        Self { x: fe_zero(), y: fe_zero(), z: fe_zero() }
    }

    fn is_infinity(&self) -> bool {
        fe_is_zero(self.z)
    }
}

fn point_double(p: JacPoint) -> JacPoint {
    if p.is_infinity() || fe_is_zero(p.y) {
        return JacPoint::infinity();
    }
    let delta = fe_sqr(p.z);
    let gamma = fe_sqr(p.y);
    let beta = fe_mul(p.x, gamma);
    // alpha = 3 * (X - delta) * (X + delta)
    let alpha_prod = fe_mul(fe_sub(p.x, delta), fe_add(p.x, delta));
    let alpha = fe_add(fe_add(alpha_prod, alpha_prod), alpha_prod);
    let b2 = fe_add(beta, beta);
    let b4 = fe_add(b2, b2);
    let b8 = fe_add(b4, b4);
    let x3 = fe_sub(fe_sqr(alpha), b8);
    let yz = fe_add(p.y, p.z);
    let z3 = fe_sub(fe_sub(fe_sqr(yz), gamma), delta);
    let g2 = fe_sqr(gamma);
    let g22 = fe_add(g2, g2);
    let g24 = fe_add(g22, g22);
    let g28 = fe_add(g24, g24);
    let y3 = fe_sub(fe_mul(alpha, fe_sub(b4, x3)), g28);
    JacPoint { x: x3, y: y3, z: z3 }
}

fn point_add(p: JacPoint, q: JacPoint) -> JacPoint {
    if p.is_infinity() {
        return q;
    }
    if q.is_infinity() {
        return p;
    }
    let z1z1 = fe_sqr(p.z);
    let z2z2 = fe_sqr(q.z);
    let u1 = fe_mul(p.x, z2z2);
    let u2 = fe_mul(q.x, z1z1);
    let s1 = fe_mul(p.y, fe_mul(q.z, z2z2));
    let s2 = fe_mul(q.y, fe_mul(p.z, z1z1));
    let h = fe_sub(u2, u1);
    let r = fe_sub(s2, s1);
    if fe_is_zero(h) {
        if fe_is_zero(r) {
            return point_double(p);
        }
        return JacPoint::infinity();
    }
    let hh = fe_sqr(h);
    let hhh = fe_mul(h, hh);
    let v = fe_mul(u1, hh);
    let v2 = fe_add(v, v);
    let x3 = fe_sub(fe_sub(fe_sqr(r), hhh), v2);
    let y3 = fe_sub(fe_mul(r, fe_sub(v, x3)), fe_mul(s1, hhh));
    let z3 = fe_mul(fe_mul(p.z, q.z), h);
    JacPoint { x: x3, y: y3, z: z3 }
}

fn point_mul(scalar: &U384, point: JacPoint) -> JacPoint {
    let mut result = JacPoint::infinity();
    for bit in (0..384).rev() {
        result = point_double(result);
        if (scalar[bit / 64] >> (bit % 64)) & 1 == 1 {
            result = point_add(result, point);
        }
    }
    result
}

fn point_to_affine(p: JacPoint) -> Option<([u8; 48], [u8; 48])> {
    if p.is_infinity() {
        return None;
    }
    let z_inv = fe_inv(p.z)?;
    let z_inv2 = fe_sqr(z_inv);
    let x = fe_mul(p.x, z_inv2);
    let y = fe_mul(p.y, fe_mul(z_inv2, z_inv));
    let x_norm = fe_to_normal(x);
    let y_norm = fe_to_normal(y);
    if cmp_limbs(&x_norm, &P) != core::cmp::Ordering::Less
        || cmp_limbs(&y_norm, &P) != core::cmp::Ordering::Less
    {
        return None;
    }
    Some((to_be48(&x_norm), to_be48(&y_norm)))
}

/// Validate a P-384 affine point (on curve, non-infinity, coordinates < p).
fn parse_point(x: &[u8; 48], y: &[u8; 48]) -> Option<JacPoint> {
    let x_limbs = from_be48(x);
    let y_limbs = from_be48(y);
    if cmp_limbs(&x_limbs, &P) != core::cmp::Ordering::Less
        || cmp_limbs(&y_limbs, &P) != core::cmp::Ordering::Less
    {
        return None;
    }
    let fx = fe_from_normal(&x_limbs);
    let fy = fe_from_normal(&y_limbs);
    // y^2 == x^3 - 3x + b (mod p)
    let lhs = fe_sqr(fy);
    let x3 = fe_mul(fe_sqr(fx), fx);
    let x2 = fe_add(fx, fx);
    let three_x = fe_add(x2, fx);
    let rhs = fe_add(fe_sub(x3, three_x), curve_b_mont());
    if lhs != rhs {
        return None;
    }
    Some(JacPoint { x: fx, y: fy, z: fe_one_mont() })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKey {
    pub x: [u8; 48],
    pub y: [u8; 48],
}

const SPKI_PREFIX: [u8; 24] = [
    0x30, 0x76, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02,
    0x01, 0x06, 0x05, 0x2b, 0x81, 0x04, 0x00, 0x22, 0x03, 0x62, 0x00, 0x04,
];

fn der_take<'a>(
    input: &'a [u8],
    pos: &mut usize,
    wanted_tag: u8,
) -> Option<&'a [u8]> {
    if *pos >= input.len() || input[*pos] != wanted_tag {
        return None;
    }
    *pos += 1;
    let first = *input.get(*pos)?;
    *pos += 1;
    let len = if first & 0x80 == 0 {
        first as usize
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 2 {
            return None;
        }
        let mut len = 0usize;
        for _ in 0..n {
            len = (len << 8) | *input.get(*pos)? as usize;
            *pos += 1;
        }
        if len < 128 {
            return None; // non-minimal DER length
        }
        len
    };
    let end = (*pos).checked_add(len)?;
    if end > input.len() {
        return None;
    }
    let out = &input[*pos..end];
    *pos = end;
    Some(out)
}

impl PublicKey {
    pub fn from_raw(x: &[u8; 48], y: &[u8; 48]) -> Option<Self> {
        parse_point(x, y)?;
        Some(Self { x: *x, y: *y })
    }

    pub fn parse_spki_der(der: &[u8]) -> Option<Self> {
        // Strict DER SubjectPublicKeyInfo for id-ecPublicKey / secp384r1.
        let mut pos = 0usize;
        let outer = der_take(der, &mut pos, 0x30)?;
        if pos != der.len() {
            return None;
        }
        let mut apos = 0usize;
        let alg = der_take(outer, &mut apos, 0x30)?;
        let bitstr = der_take(outer, &mut apos, 0x03)?;
        if apos != outer.len() || bitstr.len() != 98 || bitstr[0] != 0 {
            return None;
        }
        let mut p = 0usize;
        let oid1 = der_take(alg, &mut p, 0x06)?;
        let oid2 = der_take(alg, &mut p, 0x06)?;
        if p != alg.len() {
            return None;
        }
        const OID_EC_PUBLIC_KEY: [u8; 7] =
            [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
        const OID_SECP384R1: [u8; 5] = [0x2b, 0x81, 0x04, 0x00, 0x22];
        if oid1 != OID_EC_PUBLIC_KEY || oid2 != OID_SECP384R1 {
            return None;
        }
        let point = &bitstr[1..];
        if point.len() != 97 || point[0] != 0x04 {
            return None;
        }
        let mut x = [0u8; 48];
        let mut y = [0u8; 48];
        x.copy_from_slice(&point[1..49]);
        y.copy_from_slice(&point[49..97]);
        Self::from_raw(&x, &y)
    }

    pub fn to_spki_der(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(120);
        out.extend_from_slice(&SPKI_PREFIX);
        out.extend_from_slice(&self.x);
        out.extend_from_slice(&self.y);
        out
    }

    fn to_point(&self) -> Option<JacPoint> {
        parse_point(&self.x, &self.y)
    }
}

#[derive(Clone)]
pub struct PrivateKey {
    scalar: U384,
}

impl PrivateKey {
    pub fn from_be48(bytes: &[u8; 48]) -> Option<Self> {
        let scalar = from_be48(bytes);
        if is_zero(&scalar) || cmp_limbs(&scalar, &N) != core::cmp::Ordering::Less {
            return None;
        }
        Some(Self { scalar })
    }

    pub fn generate() -> Option<Self> {
        for _ in 0..128 {
            let mut buf = [0u8; 48];
            if !os_random(&mut buf) {
                return None;
            }
            let scalar = from_be48(&buf);
            if is_zero(&scalar) || cmp_limbs(&scalar, &N) != core::cmp::Ordering::Less {
                continue;
            }
            return Some(Self { scalar });
        }
        None
    }

    pub fn public_key(&self) -> PublicKey {
        let p = point_mul(&self.scalar, generator());
        match point_to_affine(p) {
            Some((x, y)) => PublicKey { x, y },
            None => PublicKey { x: [0; 48], y: [0; 48] },
        }
    }

    pub fn sign_sha384(&self, message: &[u8]) -> Option<[u8; 96]> {
        use sha2::{Digest, Sha384};
        let n_mod = Modulus::n();
        let digest = Sha384::digest(message);
        let mut z_bytes = [0u8; 48];
        z_bytes.copy_from_slice(&digest[..48]);
        let z = n_mod.reduce_once(&from_be48(&z_bytes));
        let g = generator();
        for _ in 0..128 {
            let mut k_buf = [0u8; 48];
            if !os_random(&mut k_buf) {
                return None;
            }
            let k = n_mod.reduce_once(&from_be48(&k_buf));
            if is_zero(&k) {
                continue;
            }
            let rp = point_mul(&k, g);
            let (rx, _) = point_to_affine(rp)?;
            let r = n_mod.reduce_once(&from_be48(&rx));
            if is_zero(&r) {
                continue;
            }
            let k_inv = n_mod.inv(&k)?;
            let rd = n_mod.mul(&r, &self.scalar);
            let sum = n_mod.add(&z, &rd);
            let s = n_mod.mul(&k_inv, &sum);
            if is_zero(&s) {
                continue;
            }
            let mut sig = [0u8; 96];
            sig[..48].copy_from_slice(&to_be48(&r));
            sig[48..].copy_from_slice(&to_be48(&s));
            return Some(sig);
        }
        None
    }

    pub fn ecdh_secret(&self, peer: &PublicKey) -> Option<[u8; 48]> {
        let q = peer.to_point()?;
        let shared = point_mul(&self.scalar, q);
        let (x, _) = point_to_affine(shared)?;
        Some(x)
    }

    /// Deterministic signing helper used by tests to verify known vectors.
    pub fn sign_sha384_with_k(&self, message: &[u8], k_bytes: &[u8; 48]) -> Option<[u8; 96]> {
        use sha2::{Digest, Sha384};
        let n_mod = Modulus::n();
        let k = from_be48(k_bytes);
        if is_zero(&k) || cmp_limbs(&k, &N) != core::cmp::Ordering::Less {
            return None;
        }
        let digest = Sha384::digest(message);
        let mut z_bytes = [0u8; 48];
        z_bytes.copy_from_slice(&digest[..48]);
        let z = n_mod.reduce_once(&from_be48(&z_bytes));
        let rp = point_mul(&k, generator());
        let (rx, _) = point_to_affine(rp)?;
        let r = n_mod.reduce_once(&from_be48(&rx));
        if is_zero(&r) {
            return None;
        }
        let k_inv = n_mod.inv(&k)?;
        let rd = n_mod.mul(&r, &self.scalar);
        let sum = n_mod.add(&z, &rd);
        let s = n_mod.mul(&k_inv, &sum);
        if is_zero(&s) {
            return None;
        }
        let mut sig = [0u8; 96];
        sig[..48].copy_from_slice(&to_be48(&r));
        sig[48..].copy_from_slice(&to_be48(&s));
        Some(sig)
    }
}

pub fn ecdsa_verify_sha384(pubkey: &PublicKey, message: &[u8], sig: &[u8; 96]) -> bool {
    use sha2::{Digest, Sha384};
    let Some(q) = pubkey.to_point() else {
        return false;
    };
    let n_mod = Modulus::n();
    let digest = Sha384::digest(message);
    let mut z_bytes = [0u8; 48];
    z_bytes.copy_from_slice(&digest[..48]);
    let z = n_mod.reduce_once(&from_be48(&z_bytes));

    let mut r_bytes = [0u8; 48];
    let mut s_bytes = [0u8; 48];
    r_bytes.copy_from_slice(&sig[..48]);
    s_bytes.copy_from_slice(&sig[48..]);
    let r = from_be48(&r_bytes);
    let s = from_be48(&s_bytes);
    if is_zero(&r) || is_zero(&s) {
        return false;
    }
    if cmp_limbs(&r, &N) != core::cmp::Ordering::Less
        || cmp_limbs(&s, &N) != core::cmp::Ordering::Less
    {
        return false;
    }
    let Some(w) = n_mod.inv(&s) else {
        return false;
    };
    let u1 = n_mod.mul(&z, &w);
    let u2 = n_mod.mul(&r, &w);
    let g = generator();
    let p1 = point_mul(&u1, g);
    let p2 = point_mul(&u2, q);
    let sum = point_add(p1, p2);
    let Some((x_bytes, _)) = point_to_affine(sum) else {
        return false;
    };
    let x = from_be48(&x_bytes);
    let x_reduced = n_mod.reduce_once(&x);
    x_reduced == r
}

// ---------------------------------------------------------------------------
// AES-256 (FIPS-197) block cipher + CTR keystream
// ---------------------------------------------------------------------------

#[rustfmt::skip]
const AES_SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const AES_RCON: [u8; 8] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80];

fn aes_sub_word(w: u32) -> u32 {
    let b = w.to_be_bytes();
    u32::from_be_bytes([
        AES_SBOX[b[0] as usize],
        AES_SBOX[b[1] as usize],
        AES_SBOX[b[2] as usize],
        AES_SBOX[b[3] as usize],
    ])
}

fn aes_xtime(b: u8) -> u8 {
    (b << 1) ^ if b & 0x80 != 0 { 0x1b } else { 0x00 }
}

#[derive(Clone)]
pub struct Aes256 {
    round_keys: [[u8; 16]; 15],
}

impl Aes256 {
    pub fn new(key: &[u8; 32]) -> Self {
        let mut w = [0u32; 60];
        for i in 0..8 {
            w[i] = u32::from_be_bytes([
                key[i * 4],
                key[i * 4 + 1],
                key[i * 4 + 2],
                key[i * 4 + 3],
            ]);
        }
        for i in 8..60 {
            let mut temp = w[i - 1];
            if i % 8 == 0 {
                let rotated = temp.rotate_left(8);
                let subbed = aes_sub_word(rotated);
                temp = subbed ^ ((AES_RCON[i / 8 - 1] as u32) << 24);
            } else if i % 8 == 4 {
                temp = aes_sub_word(temp);
            }
            w[i] = w[i - 8] ^ temp;
        }
        let mut round_keys = [[0u8; 16]; 15];
        for r in 0..15 {
            for c in 0..4 {
                round_keys[r][c * 4..c * 4 + 4]
                    .copy_from_slice(&w[r * 4 + c].to_be_bytes());
            }
        }
        Self { round_keys }
    }

    pub fn encrypt_block(&self, block: &[u8; 16]) -> [u8; 16] {
        let mut s = *block;
        for i in 0..16 {
            s[i] ^= self.round_keys[0][i];
        }
        for round in 1..15 {
            for b in s.iter_mut() {
                *b = AES_SBOX[*b as usize];
            }
            let old = s;
            for col in 0..4 {
                s[col * 4] = old[col * 4];
                s[1 + col * 4] = old[1 + 4 * ((col + 1) % 4)];
                s[2 + col * 4] = old[2 + 4 * ((col + 2) % 4)];
                s[3 + col * 4] = old[3 + 4 * ((col + 3) % 4)];
            }
            if round < 14 {
                for col in 0..4 {
                    let i = col * 4;
                    let a0 = s[i];
                    let a1 = s[i + 1];
                    let a2 = s[i + 2];
                    let a3 = s[i + 3];
                    let t = a0 ^ a1 ^ a2 ^ a3;
                    s[i] = a0 ^ t ^ aes_xtime(a0 ^ a1);
                    s[i + 1] = a1 ^ t ^ aes_xtime(a1 ^ a2);
                    s[i + 2] = a2 ^ t ^ aes_xtime(a2 ^ a3);
                    s[i + 3] = a3 ^ t ^ aes_xtime(a3 ^ a0);
                }
            }
            for i in 0..16 {
                s[i] ^= self.round_keys[round][i];
            }
        }
        s
    }
}

#[derive(Clone)]
pub struct AesCtr {
    cipher: Aes256,
    counter: [u8; 16],
    keystream: [u8; 16],
    used: usize,
}

impl AesCtr {
    pub fn new(key: &[u8; 32], iv: &[u8; 16]) -> Self {
        Self {
            cipher: Aes256::new(key),
            counter: *iv,
            keystream: [0u8; 16],
            used: 16,
        }
    }

    fn refill(&mut self) {
        self.keystream = self.cipher.encrypt_block(&self.counter);
        for i in (0..16).rev() {
            let (v, carry) = self.counter[i].overflowing_add(1);
            self.counter[i] = v;
            if !carry {
                break;
            }
        }
        self.used = 0;
    }

    pub fn apply(&mut self, data: &mut [u8]) {
        let mut offset = 0usize;
        while offset < data.len() {
            if self.used >= 16 {
                self.refill();
            }
            let n = (16 - self.used).min(data.len() - offset);
            for i in 0..n {
                data[offset + i] ^= self.keystream[self.used + i];
            }
            self.used += n;
            offset += n;
        }
    }
}

// ---------------------------------------------------------------------------
// MD5 (RFC 1321) for the Bedrock XUID -> v3 UUID derivation
// ---------------------------------------------------------------------------

pub fn md5(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9,
        14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4,
        11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = f
                .wrapping_add(a)
                .wrapping_add(K[i])
                .wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(tmp.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

/// Bedrock/PocketMine/gophertunnel XUID -> UUID v3:
/// `md5("pocket-auth-1-xuid:" + xuid)` with version 3 / RFC 4122 variant.
pub fn uuid_from_xuid(xuid: &str) -> [u8; 16] {
    let mut data = Vec::with_capacity(20 + xuid.len());
    data.extend_from_slice(b"pocket-auth-1-xuid:");
    data.extend_from_slice(xuid.as_bytes());
    let mut out = md5(&data);
    out[6] = (out[6] & 0x0f) | 0x30;
    out[8] = (out[8] & 0x3f) | 0x80;
    out
}

// ---------------------------------------------------------------------------
// OS randomness
// ---------------------------------------------------------------------------

#[cfg(unix)]
pub fn os_random(buf: &mut [u8]) -> bool {
    use std::fs::File;
    let mut file = match File::open("/dev/urandom") {
        Ok(f) => f,
        Err(_) => return false,
    };
    let mut filled = 0usize;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => return false,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    true
}

#[cfg(windows)]
pub fn os_random(buf: &mut [u8]) -> bool {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(
            hAlgorithm: *mut core::ffi::c_void,
            pbBuffer: *mut u8,
            cbBuffer: u32,
            dwFlags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    if buf.len() > u32::MAX as usize {
        return false;
    }
    let status = unsafe {
        BCryptGenRandom(
            core::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    status == 0
}

#[cfg(not(any(unix, windows)))]
pub fn os_random(_buf: &mut [u8]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex48(s: &str) -> [u8; 48] {
        let mut out = [0u8; 48];
        for i in 0..48 {
            out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    fn hex96(s: &str) -> [u8; 96] {
        let mut out = [0u8; 96];
        for i in 0..96 {
            out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    fn hex_bytes(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn p384_scalar_mul_matches_reference_vector() {
        let d = hex48(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\
             0123456789abcdef0123456789abcdef",
        );
        let key = PrivateKey::from_be48(&d).unwrap();
        let pubkey = key.public_key();
        assert_eq!(
            hex48("5c86a47f40f6edcd68ca1e3d112522dc8ac91ce4c10b743ad3e8e2538f30be488d50037a01b940ddc6df8d7465ae1626"),
            pubkey.x
        );
        assert_eq!(
            hex48("789e5cd6244c79a83bb7d3a3e7138eb9d1f216aafd215b9debc8950d86cc401a11ebc929d03e3aae321f375608aa3143"),
            pubkey.y
        );
    }

    #[test]
    fn ecdsa_es384_verify_vector_and_tamper_rejection() {
        let d = hex48(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\
             0123456789abcdef0123456789abcdef",
        );
        let msg = b"velors-auth-test-vector";
        let key = PrivateKey::from_be48(&d).unwrap();
        let pubkey = key.public_key();
        let sig = hex96(
            "6cb103126e9bfa95ec8127fabe206931e8902a0ef2bd097cee7ebfcf3fc21ef8\
             0ff7cc83f6b53af0ba278ceaf0cda39c\
             1354ae6c2ce1322448741239ac1fcfa0fea4b59d5633c10a911a298e1032816d\
             f4cf1f042cd5182802e35a7ae40184f8",
        );
        assert!(ecdsa_verify_sha384(&pubkey, msg, &sig));
        assert!(!ecdsa_verify_sha384(&pubkey, b"tampered-message", &sig));
        let mut bad = sig;
        bad[95] ^= 1;
        assert!(!ecdsa_verify_sha384(&pubkey, msg, &bad));
        let mut zero = sig;
        for b in &mut zero[..48] {
            *b = 0;
        }
        assert!(!ecdsa_verify_sha384(&pubkey, msg, &zero));
    }

    #[test]
    fn ecdsa_sign_roundtrip_and_ecdh_match() {
        let mut d = [0u8; 48];
        d[47] = 7;
        let key = PrivateKey::from_be48(&d).unwrap();
        let sig = key.sign_sha384(b"roundtrip").unwrap();
        assert!(ecdsa_verify_sha384(&key.public_key(), b"roundtrip", &sig));
        assert!(!ecdsa_verify_sha384(&key.public_key(), b"other", &sig));

        let mut d2 = [0u8; 48];
        d2[47] = 11;
        let other = PrivateKey::from_be48(&d2).unwrap();
        let s1 = key.ecdh_secret(&other.public_key()).unwrap();
        let s2 = other.ecdh_secret(&key.public_key()).unwrap();
        assert_eq!(s1, s2);
        let sig_vec = hex96(
            "6cb103126e9bfa95ec8127fabe206931e8902a0ef2bd097cee7ebfcf3fc21ef8\
             0ff7cc83f6b53af0ba278ceaf0cda39c\
             1354ae6c2ce1322448741239ac1fcfa0fea4b59d5633c10a911a298e1032816d\
             f4cf1f042cd5182802e35a7ae40184f8",
        );
        let d1 = hex48(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\
             0123456789abcdef0123456789abcdef",
        );
        let k = hex48(
            "0fedcba9876543210fedcba9876543210fedcba9876543210fedcba987654321\
             0fedcba9876543210fedcba987654321",
        );
        let fixed = PrivateKey::from_be48(&d1)
            .unwrap()
            .sign_sha384_with_k(b"velors-auth-test-vector", &k)
            .unwrap();
        assert_eq!(fixed, sig_vec);
    }

    #[test]
    fn off_curve_and_bad_der_keys_rejected() {
        let d = hex48(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\
             0123456789abcdef0123456789abcdef",
        );
        let key = PrivateKey::from_be48(&d).unwrap();
        let pubkey = key.public_key();
        let mut der = pubkey.to_spki_der();
        assert_eq!(der.len(), 120);
        assert_eq!(PublicKey::parse_spki_der(&der).unwrap(), pubkey);
        der[119] ^= 1;
        assert!(PublicKey::parse_spki_der(&der).is_none());
        der[0] = 0x31;
        assert!(PublicKey::parse_spki_der(&der).is_none());
        let mut bad = pubkey.clone();
        bad.y[47] ^= 1;
        assert!(PublicKey::from_raw(&bad.x, &bad.y).is_none());
        let mut zero = [0u8; 48];
        zero[47] = 1;
        assert!(PrivateKey::from_be48(&zero).is_some());
        let zero_key = PrivateKey::from_be48(&[0u8; 48]);
        assert!(zero_key.is_none());
    }

    #[test]
    fn aes256_fips197_and_ctr_vector() {
        let mut key = [0u8; 32];
        for i in 0..32 {
            key[i] = i as u8;
        }
        let mut pt = [0u8; 16];
        for i in 0..16 {
            pt[i] = (i * 0x11) as u8;
        }
        let aes = Aes256::new(&key);
        let ct = aes.encrypt_block(&pt);
        assert_eq!(
            ct,
            [
                0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90,
                0x4b, 0x49, 0x60, 0x89,
            ]
        );
        let mut iv = [0u8; 16];
        iv[..12].copy_from_slice(&key[..12]);
        iv[15] = 2;
        let mut ctr = AesCtr::new(&key, &iv);
        let mut data = b"velors-encryption-test-payload-0123456789abcdef".to_vec();
        ctr.apply(&mut data);
        let expected = hex_bytes(
            "3167ba74b796ef7ee322e5f2c19d1102edfbf351830f720c591e89ea7c0d2d82\
             30229dc89af725a04dc51d8eece24e",
        );
        assert_eq!(data, expected);
    }

    #[test]
    fn md5_and_xuid_uuid_vectors() {
        assert_eq!(
            md5(b""),
            [
                0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04, 0xe9, 0x80, 0x09, 0x98,
                0xec, 0xf8, 0x42, 0x7e,
            ]
        );
        assert_eq!(
            md5(b"abc"),
            [
                0x90, 0x01, 0x50, 0x98, 0x3c, 0xd2, 0x4f, 0xb0, 0xd6, 0x96, 0x3f, 0x7d,
                0x28, 0xe1, 0x7f, 0x72,
            ]
        );
        let uuid = uuid_from_xuid("2535412345678901");
        assert_eq!(
            uuid,
            [
                0x6f, 0x90, 0x27, 0x1b, 0xf9, 0xe0, 0x3d, 0x59, 0xb0, 0x57, 0x14, 0x07,
                0x6b, 0x34, 0xdb, 0x63,
            ]
        );
    }

    #[test]
    fn os_random_fills_buffer() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        assert!(os_random(&mut a));
        assert!(os_random(&mut b));
        assert_ne!(a, b);
        assert_ne!(a, [0u8; 32]);
    }
}
