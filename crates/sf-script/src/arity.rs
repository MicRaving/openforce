// SPDX-License-Identifier: GPL-3.0-or-later
//! Arity: how many arguments a binding takes - modelled honestly, because it is not known.
//!
//! The parent's name register (`knowledge/payloads/findings/SCRIPT_API_SURFACE.h`, the source
//! of [`crate::surface`]) says it in its own header: the declarations' argument counts are not
//! yet recovered. Every one of the 757 declarations therefore carries [`Arity::Unknown`] in
//! the binding layer, and a declared count is written down only when something measured it.
//!
//! The register is filled from two independent directions, and they are kept apart on purpose:
//!
//! * **declared arity** - what the engine's tolua++ wrapper checks. A wrapper checks one
//!   argument per parameter before it forwards them to the engine, one `luaL_check*` call per
//!   parameter, so the wrapper's Lua parameter count is `checks - 2` (the leading
//!   `lua_State*` operand and the receiver are not Lua arguments). Decoding that run for each
//!   wrapper address is what makes an entry [`Arity::Known`], and it is not done yet;
//! * **observed arity** - what the official scripts in `game_data/lua_sources` actually pass
//!   at their call sites ([`crate::observed`]). A call site is a **lower bound** on the
//!   declared arity, never the declared arity, because Lua lets a caller pass fewer arguments
//!   than the function declares. Observed counts live in [`Arity::Observed`] and never become
//!   `Known`.
//!
//! Until declared-arity evidence exists a guessed count is indistinguishable from a measured
//! one, so none is written down.

/// How many arguments a binding takes.
///
/// The count is of the arguments a script writes inside the call's parentheses. A class
/// method's receiver does not count, matching the register's `checks - 2` convention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arity {
    /// The wrapper's parameter count is not recovered. `checked_at_runtime` records whether
    /// the implementation still validates what it is handed (argument types, and any count it
    /// can defend) instead of trusting the caller.
    Unknown { checked_at_runtime: bool },
    /// A count **measured from the official scripts' call sites**: the name was called with
    /// between `min` and `max` explicit arguments at `sites` call sites (the histogram behind
    /// them is `evidence/script_api_arity.csv`).
    ///
    /// This is a **lower bound** on the declared arity and is deliberately its own variant: a
    /// script that writes two arguments proves the wrapper declares *at least* two parameters
    /// and nothing more, so `Observed` never answers the question `Known` answers.
    Observed {
        min: usize,
        max: usize,
        sites: usize,
    },
    /// A count with evidence from the original wrapper. `max == usize::MAX` means `min` or
    /// more arguments.
    Known { min: usize, max: usize },
    /// The count of a binding **this project implements itself** (the worked examples in
    /// [`crate::demo`]). It is a fact about our function, not a claim about the engine's
    /// wrapper, and the two are separate variants so a demonstration binding can never be
    /// read as evidence about the original.
    Host { min: usize, max: usize },
}

impl Arity {
    /// The arity of a declaration whose wrapper has not been decoded yet.
    pub const fn unrecovered() -> Arity {
        Arity::Unknown {
            checked_at_runtime: false,
        }
    }

    /// An arity measured from `sites` call sites of the official scripts, all of which passed
    /// between `min` and `max` arguments. It stays a lower bound: see the variant's docs.
    pub const fn observed(min: usize, max: usize, sites: usize) -> Arity {
        Arity::Observed { min, max, sites }
    }

    /// An arity **decoded from the original wrapper**: it reads `min` explicit arguments and
    /// ignores any extras, so the accepted range is `min` or more. Decoded from the golden
    /// binary by `evidence/decode_wrapper_arity.py`; see [`crate::declared_table`].
    pub const fn declared(min: usize) -> Arity {
        Arity::Known {
            min,
            max: usize::MAX,
        }
    }

    /// Does this arity accept a call with `n` explicit arguments?
    pub fn accepts(self, n: usize) -> bool {
        match self {
            // Nothing to check against, so nothing to refuse. An observation is a lower bound
            // on the wrapper's declaration, not the declaration, so it cannot refuse either:
            // a script legally passing fewer arguments than the engine declares must still run.
            Arity::Unknown { .. } | Arity::Observed { .. } => true,
            Arity::Known { min, max } | Arity::Host { min, max } => n >= min && n <= max,
        }
    }

    /// Whether the count came from evidence about the original wrapper.
    pub fn is_known(self) -> bool {
        matches!(self, Arity::Known { .. })
    }

    /// Whether the count was measured from call sites (a lower bound, never a declaration).
    pub fn is_observed(self) -> bool {
        matches!(self, Arity::Observed { .. })
    }

    /// The count as a phrase for an error message: `1`, `2 to 4`, `3 or more`.
    pub fn describe(self) -> String {
        match self {
            Arity::Unknown { .. } => "an unknown number of".to_string(),
            Arity::Observed { min, sites, .. } => {
                format!("at least {min} (observed at {sites} call sites)")
            }
            Arity::Known { min, max } | Arity::Host { min, max } => {
                if min == max {
                    format!("{min}")
                } else if max == usize::MAX {
                    format!("{min} or more")
                } else {
                    format!("{min} to {max}")
                }
            }
        }
    }
}
