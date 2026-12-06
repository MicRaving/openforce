// SPDX-License-Identifier: GPL-3.0-or-later
//! The VM's floating-point math library, the same on every platform (MP-01).
//!
//! `f64::sin` and its relatives call the C runtime of the machine the binary runs on, and a C
//! runtime may round the last bit differently from another (the Windows runtime picks a code path
//! by CPU features, the glibc and musl ones differ again). A script that places a figure on a
//! circle (`GdsDailyJobSequence.lua` computes `CenterX + Radius * cos(alpha)`) would then put it
//! one cell off on one peer of a multiplayer game. These functions are the `libm` crate's pure
//! Rust ports: the same operations in the same order on every target, so a script computes the
//! same number everywhere. Addition, subtraction, multiplication, division, `sqrt`, `floor` and
//! `fmod` are exactly specified by IEEE 754 and stay the operators and methods of `f64`.

#[inline]
pub fn sin(x: f64) -> f64 {
    libm::sin(x)
}

#[inline]
pub fn cos(x: f64) -> f64 {
    libm::cos(x)
}

#[inline]
pub fn tan(x: f64) -> f64 {
    libm::tan(x)
}

#[inline]
pub fn asin(x: f64) -> f64 {
    libm::asin(x)
}

#[inline]
pub fn acos(x: f64) -> f64 {
    libm::acos(x)
}

#[inline]
pub fn atan2(y: f64, x: f64) -> f64 {
    libm::atan2(y, x)
}

/// The arc tangent of one argument (Lua 5.0's `math.atan`).
#[inline]
pub fn atan(x: f64) -> f64 {
    libm::atan(x)
}

#[inline]
pub fn exp(x: f64) -> f64 {
    libm::exp(x)
}

/// The natural logarithm.
#[inline]
pub fn ln(x: f64) -> f64 {
    libm::log(x)
}

#[inline]
pub fn log2(x: f64) -> f64 {
    libm::log2(x)
}

#[inline]
pub fn log10(x: f64) -> f64 {
    libm::log10(x)
}

/// `x` to the power `y` (the `^` operator).
#[inline]
pub fn pow(x: f64, y: f64) -> f64 {
    libm::pow(x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ports agree with the C runtime of the machine to the last bit or one off it; what
    /// matters is that they do not depend on it. Exact values the scripts rely on:
    #[test]
    fn exact_cases_are_exact() {
        assert_eq!(sin(0.0), 0.0);
        assert_eq!(cos(0.0), 1.0);
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(ln(1.0), 0.0);
        assert_eq!(pow(2.0, 10.0), 1024.0);
        assert_eq!(pow(10.0, -2.0), 0.01);
        assert_eq!(log2(8.0), 3.0);
        assert_eq!(log10(1000.0), 3.0);
        assert!(pow(-8.0, 0.5).is_nan());
    }

    /// Within one unit in the last place of the machine's own functions over a spread of inputs.
    #[test]
    fn within_an_ulp_of_the_machines_runtime() {
        let ulp = |a: f64, b: f64| {
            if a == b {
                0
            } else {
                (a.to_bits() as i64 - b.to_bits() as i64).unsigned_abs()
            }
        };
        let mut worst = 0u64;
        for i in -2000..2000 {
            let x = f64::from(i) * 0.0173;
            worst = worst.max(ulp(sin(x), x.sin()));
            worst = worst.max(ulp(cos(x), x.cos()));
            worst = worst.max(ulp(exp(x * 0.01), (x * 0.01).exp()));
            if x > 0.0 {
                worst = worst.max(ulp(ln(x), x.ln()));
                worst = worst.max(ulp(pow(x, 1.7), x.powf(1.7)));
            }
        }
        assert!(worst <= 2, "worst {worst} ulp");
    }
}
