//! pint's `UnitRegistry` (0.26.2) as upstream's two registries hold it: the
//! unit, prefix and dimension definitions ([`super::tables`], generated from
//! the loaded registries), unit-name resolution with prefixes and plurals
//! (`get_name`, which defines each prefixed unit it resolves, as pint does),
//! `parse_units`, dimensionality, root units and conversion, including the
//! offset and logarithmic units of `NonMultiplicativeRegistry`.
//!
//! PARITY: pint memoises dimensionalities, root units and conversion factors
//! per registry, keyed by `UnitsContainer` (whose equality ignores the order
//! of its units, and `1 == 1.0`), and keeps each prefixed unit `get_name`
//! defines. Upstream's registries live for the whole process
//! (`unit_conversion.REGISTRIES` and the `lru_cache` of `get_unit_registry`),
//! so a result can depend on what was converted before: two orders of the
//! same units multiply their factors in different orders, and a unit such as
//! `kilomillimeter` resolves only once `millimeter` has been defined. [`State`]
//! is that memory, one per registry, for the life of the process.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use num_bigint::BigInt;
use num_traits::{FromPrimitive, Zero};

use super::num::{Num, PyErr, PyResult};
use super::pinteval::{ParseError, apply_preprocessors, helper_from_string, py_strip};
use super::tables;
use crate::pyfmt::py_repr_str;

/// A number in the generated tables: Python's `int` or `float`.
#[derive(Debug, Clone, Copy)]
pub(super) enum TNum {
    I(i128),
    F(f64),
}

impl TNum {
    pub fn num(self) -> Num {
        match self {
            TNum::I(i) => Num::Int(BigInt::from(i)),
            TNum::F(f) => Num::Float(f),
        }
    }
}

/// A unit's converter.
#[derive(Debug, Clone, Copy)]
pub(super) enum Conv {
    Scale(TNum),
    /// Scale and offset.
    Offset(TNum, TNum),
    /// Scale, logarithm base and factor.
    Log(TNum, TNum, TNum),
}

/// A `UnitDefinition`.
#[derive(Debug)]
pub(super) struct UnitDef {
    pub name: &'static str,
    pub conv: Conv,
    pub reference: Option<&'static [(&'static str, TNum)]>,
    pub is_base: bool,
}

/// What ucumvert's `simple_unit` returns for an atom (with its prefix).
#[derive(Debug)]
pub(super) enum SimpleUnit {
    /// A quantity: magnitude and units.
    Quantity(TNum, &'static [(&'static str, TNum)]),
    /// The exception it raises: class and `str()`.
    Raises(&'static str, &'static str),
}

/// A unit definition, from the tables or defined at run time by `get_name`.
#[derive(Debug, Clone)]
enum Def {
    Static(&'static UnitDef),
    /// A prefixed unit: its name, the prefix's scale and the unit it scales.
    Prefixed(String, TNum, String),
}

impl Def {
    fn name(&self) -> &str {
        match self {
            Def::Static(d) => d.name,
            Def::Prefixed(n, _, _) => n,
        }
    }

    fn conv(&self) -> Conv {
        match self {
            Def::Static(d) => d.conv,
            Def::Prefixed(_, s, _) => Conv::Scale(*s),
        }
    }

    fn scale(&self) -> Num {
        match self.conv() {
            Conv::Scale(s) | Conv::Offset(s, _) | Conv::Log(s, _, _) => s.num(),
        }
    }

    fn is_base(&self) -> bool {
        matches!(self, Def::Static(d) if d.is_base)
    }

    fn is_multiplicative(&self) -> bool {
        match self.conv() {
            Conv::Scale(_) => true,
            Conv::Offset(_, o) => o.num().is_zero(),
            Conv::Log(..) => false,
        }
    }

    fn is_logarithmic(&self) -> bool {
        matches!(self.conv(), Conv::Log(..))
    }

    fn reference(&self) -> Option<Container> {
        match self {
            Def::Static(d) => d
                .reference
                .map(|r| Container(r.iter().map(|(k, v)| ((*k).to_string(), v.num())).collect())),
            Def::Prefixed(_, _, unit) => Some(Container(vec![(unit.clone(), Num::int(1))])),
        }
    }
}

/// A `UnitsContainer`: units (or dimensions) with their exponents, in
/// insertion order.
#[derive(Debug, Clone, Default)]
pub(super) struct Container(pub Vec<(String, Num)>);

/// A [`Container`] as a hash key: equal exactly when the containers compare
/// equal in Python.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct CKey(Vec<(String, KNum)>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum KNum {
    Int(BigInt),
    Float(u64),
}

fn knum(n: &Num) -> Option<KNum> {
    match n {
        Num::Int(i) => Some(KNum::Int(i.clone())),
        Num::Float(f) if f.is_nan() => None,
        Num::Float(f) if f.is_finite() && f.fract() == 0.0 => BigInt::from_f64(*f).map(KNum::Int),
        Num::Float(f) => Some(KNum::Float(f.to_bits())),
        Num::Huge(_) | Num::Complex(_) => None,
    }
}

fn key_error(key: &str) -> PyErr {
    PyErr::new("KeyError", py_repr_str(key))
}

impl Container {
    pub fn get(&self, key: &str) -> Option<&Num> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `UnitsContainer.add(key, value)`: the exponent plus `value`, the unit
    /// dropped when that is 0 (`KeyError` if it was not there).
    pub fn add(&self, key: &str, value: &Num) -> PyResult<Container> {
        let value = normalize(value)?;
        let old = self.get(key).cloned().unwrap_or(Num::int(0));
        let newval = old.add(&value)?;
        let mut new = self.clone();
        if newval.is_zero() {
            let Some(i) = new.0.iter().position(|(k, _)| k == key) else {
                return Err(key_error(key));
            };
            new.0.remove(i);
        } else {
            match new.0.iter_mut().find(|(k, _)| k == key) {
                Some(entry) => entry.1 = newval,
                None => new.0.push((key.to_string(), newval)),
            }
        }
        Ok(new)
    }

    /// `self * other` (`__mul__`), or `self / other` (`__truediv__`).
    pub fn combine(&self, other: &Container, divide: bool) -> PyResult<Container> {
        let mut new = self.clone();
        for (k, v) in &other.0 {
            let v = if divide { normalize(v)? } else { v.clone() };
            let pos = match new.0.iter().position(|(n, _)| n == k) {
                Some(i) => i,
                None => {
                    new.0.push((k.clone(), Num::int(0)));
                    new.0.len() - 1
                }
            };
            let updated = if divide {
                new.0[pos].1.sub(&v)?
            } else {
                new.0[pos].1.add(&v)?
            };
            if updated.is_zero() {
                new.0.remove(pos);
            } else {
                new.0[pos].1 = updated;
            }
        }
        Ok(new)
    }

    /// `self ** n`: every exponent times `n`, none dropped.
    pub fn pow(&self, n: &Num) -> PyResult<Container> {
        let mut new = self.clone();
        for entry in &mut new.0 {
            entry.1 = entry.1.mul(n)?;
        }
        Ok(new)
    }

    fn remove(&self, key: &str) -> Container {
        Container(self.0.iter().filter(|(k, _)| k != key).cloned().collect())
    }

    /// `self == other`: the same units with equal exponents, in any order.
    pub fn py_eq(&self, other: &Container) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .all(|(k, v)| other.get(k).is_some_and(|w| v.eq(w)))
    }

    pub fn key(&self) -> Option<CKey> {
        let mut items = Vec::with_capacity(self.0.len());
        for (k, v) in &self.0 {
            items.push((k.clone(), knum(v)?));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        Some(CKey(items))
    }

    /// `str(UnitsContainer)`: pint's default format, in container order.
    pub fn to_str(&self) -> PyResult<String> {
        format_units(&self.0, false)
    }
}

/// `UnitsContainer._normalize_nonfloat_value`: a `complex` exponent becomes
/// `float`, which raises.
fn normalize(v: &Num) -> PyResult<Num> {
    if let Num::Complex(_) = v {
        v.to_f64()?;
    }
    Ok(v.clone())
}

/// pint's default unit format (`DefaultFormatter.format_unit`): units with a
/// non-negative exponent, then ` / ` and the others; an exponent other than
/// 1 as ` ** n` (`"{:n}"` of its absolute value). `sort` orders each part by
/// unit name, as `str(Quantity)` does.
pub(super) fn format_units(items: &[(String, Num)], sort: bool) -> PyResult<String> {
    if items.is_empty() {
        return Ok("dimensionless".into());
    }
    let mut num: Vec<&(String, Num)> = Vec::new();
    let mut den: Vec<&(String, Num)> = Vec::new();
    for item in items {
        if item.1.is_negative()? {
            den.push(item);
        } else {
            num.push(item);
        }
    }
    if sort {
        num.sort_by(|a, b| a.0.cmp(&b.0));
        den.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let term = |(name, v): &(String, Num), unit: bool| -> PyResult<String> {
        if unit {
            Ok(name.clone())
        } else {
            Ok(format!("{name} ** {}", v.abs()?.format_n()?))
        }
    };
    let mut pos = Vec::new();
    for item in &num {
        pos.push(term(item, item.1.is_one())?);
    }
    let mut neg = Vec::new();
    for item in &den {
        neg.push(term(item, item.1.is_minus_one())?);
    }
    let pos_ret = if pos.is_empty() {
        "1".to_string()
    } else {
        pos.join(" * ")
    };
    if neg.is_empty() {
        return Ok(pos_ret);
    }
    Ok(format!("{pos_ret} / {}", neg.join(" / ")))
}

/// Which registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RegKind {
    /// `pint.UnitRegistry()`.
    Default,
    /// `ucumvert.PintUcumRegistry()`.
    Ucum,
}

/// The memory of one registry (see the module documentation).
#[derive(Default)]
pub(super) struct State {
    prefixed: HashMap<String, Def>,
    parse_cache: HashMap<String, Container>,
    dim_cache: HashMap<CKey, Container>,
    root_cache: HashMap<CKey, (Option<Num>, Container)>,
    conv_cache: HashMap<(CKey, CKey), Num>,
}

static DEFAULT_STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
static UCUM_STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

/// How many prefixed units each registry has defined: a name may resolve
/// differently once another is.
static GENERATIONS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The generation of `kind`'s registry (see [`GENERATIONS`]).
pub(super) fn generation(kind: RegKind) -> u64 {
    GENERATIONS[kind as usize].load(Ordering::Acquire)
}

/// A registry, with its state locked for the call.
pub(super) struct Registry {
    kind: RegKind,
    st: MutexGuard<'static, State>,
}

/// The exception pint raises, or a conversion this port does not follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    Raised(PyErr),
    Unsupported,
}

impl From<PyErr> for Failure {
    fn from(e: PyErr) -> Self {
        Failure::Raised(e)
    }
}

impl From<ParseError> for Failure {
    fn from(e: ParseError) -> Self {
        match e {
            ParseError::Raised(e) => Failure::Raised(e),
            ParseError::Unsupported => Failure::Unsupported,
        }
    }
}

pub(super) type FResult<T> = Result<T, Failure>;

/// `DimensionalityError` (its message is never shown: upstream replaces it).
pub(super) fn dimensionality_error() -> PyErr {
    PyErr::new("DimensionalityError", "")
}

fn undefined(name: &str) -> PyErr {
    PyErr::new(
        "UndefinedUnitError",
        format!("'{name}' is not defined in the unit registry"),
    )
}

/// `OffsetUnitCalculusError(units1, units2)`'s message.
pub(super) fn offset_error_message(units: &[String]) -> String {
    format!(
        "Ambiguous operation with offset unit ({}). See \
         https://pint.readthedocs.io/en/stable/user/nonmult.html for guidance.",
        units.join(", ")
    )
}

/// What [`Registry::plan_convert`] found.
#[derive(Debug, Clone)]
pub(super) enum ConvPlan {
    Identity,
    /// `value * factor`, with `float(factor)` (or its failure).
    Factor(PyResult<f64>),
    NonMultiplicative(NonMultiplicative),
}

/// `NonMultiplicativeRegistry._convert` past its checks: the source's offset
/// or logarithmic unit to its reference, the conversion factor, the target's
/// from its reference.
#[derive(Debug, Clone)]
pub(super) struct NonMultiplicative {
    to_reference: Option<Conv>,
    factor: FResult<Num>,
    from_reference: Option<Conv>,
}

impl NonMultiplicative {
    /// The converted value, in pint's order of operations.
    pub fn apply(&self, value: Num) -> FResult<Num> {
        let mut value = value;
        if let Some(conv) = self.to_reference {
            value = to_reference(conv, &value)?;
        }
        value = value.mul(&self.factor.clone()?)?;
        if let Some(conv) = self.from_reference {
            value = from_reference(conv, &value)?;
        }
        Ok(value)
    }
}

/// A dimension of the tables: its name and, if derived, its definition.
pub(super) type DimEntry = (&'static str, Option<&'static [(&'static str, TNum)]>);

/// The prefix and the unit a name splits into.
type Candidate = (&'static str, String);

impl Registry {
    pub fn lock(kind: RegKind) -> Self {
        let st = match kind {
            RegKind::Default => &DEFAULT_STATE,
            RegKind::Ucum => &UCUM_STATE,
        };
        let st = st.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Self { kind, st }
    }

    pub fn kind(&self) -> RegKind {
        self.kind
    }

    fn units_table(&self) -> &'static [(&'static str, u16)] {
        match self.kind {
            RegKind::Default => &tables::DEFAULT_UNITS,
            RegKind::Ucum => &tables::UCUM_UNITS,
        }
    }

    fn dims_table(&self) -> &'static [DimEntry] {
        match self.kind {
            RegKind::Default => &tables::DEFAULT_DIMS,
            RegKind::Ucum => &tables::UCUM_DIMS,
        }
    }

    /// `self._units[name]`.
    fn lookup(&self, name: &str) -> Option<Def> {
        if let Some(d) = self.st.prefixed.get(name) {
            return Some(d.clone());
        }
        let table = self.units_table();
        table
            .binary_search_by(|(k, _)| k.as_bytes().cmp(name.as_bytes()))
            .ok()
            .map(|i| Def::Static(&tables::UNIT_DEFS[usize::from(table[i].1)]))
    }

    fn lookup_known(&self, name: &str) -> PyResult<Def> {
        self.lookup(name).ok_or_else(|| key_error(name))
    }

    /// `parse_unit_name`: `(prefix, unit)` for each way `name` is a prefix,
    /// a unit and an optional plural `s`, those with a prefix preferred.
    fn parse_unit_name(&self, name: &str) -> Vec<Candidate> {
        let mut candidates: Vec<Candidate> = Vec::new();
        for suffix in ["", "s"] {
            for (key, pname, _) in &tables::PREFIXES {
                if !(name.starts_with(key) && name.ends_with(suffix)) {
                    continue;
                }
                let mut rest = &name[key.len()..];
                if !suffix.is_empty() {
                    rest = rest.strip_suffix('s').unwrap_or("");
                    if rest.chars().count() == 1 {
                        continue;
                    }
                }
                if let Some(def) = self.lookup(rest) {
                    let c = (*pname, def.name().to_string());
                    if !candidates.contains(&c) {
                        candidates.push(c);
                    }
                }
            }
        }
        let snapshot = candidates.clone();
        for (p, u) in snapshot {
            if !p.is_empty() {
                let joined = format!("{p}{u}");
                candidates.retain(|(cp, cu)| !(cp.is_empty() && *cu == joined));
            }
        }
        candidates
    }

    /// `get_name(name)`: the canonical name, defining a prefixed unit the
    /// first time one is met.
    pub fn get_name(&mut self, name: &str) -> PyResult<String> {
        if name == "dimensionless" {
            return Ok(String::new());
        }
        if let Some(d) = self.lookup(name) {
            return Ok(d.name().to_string());
        }
        let candidates = self.parse_unit_name(name);
        let Some((prefix, unit)) = candidates.into_iter().next() else {
            return Err(undefined(name));
        };
        if prefix.is_empty() {
            return Ok(unit);
        }
        if !self.lookup_known(&unit)?.is_multiplicative() {
            return Err(PyErr::new(
                "OffsetUnitCalculusError",
                offset_error_message(&["Prefixing a unit requires multiplying the unit.".into()]),
            ));
        }
        let full = format!("{prefix}{unit}");
        let scale = tables::PREFIXES
            .iter()
            .find(|(k, _, _)| *k == prefix)
            .map_or(TNum::I(1), |p| p.2);
        let new = !self.st.prefixed.contains_key(&full);
        self.st
            .prefixed
            .insert(full.clone(), Def::Prefixed(full.clone(), scale, unit));
        if new {
            GENERATIONS[self.kind as usize].fetch_add(1, Ordering::AcqRel);
        }
        Ok(full)
    }

    /// `parse_units_as_container(input_string)` with `as_delta=True`.
    pub fn parse_units(&mut self, input: &str) -> FResult<Container> {
        // pint looks its cache up by the string as given and stores the
        // string as preprocessed and stripped; preprocessing twice changes
        // nothing, so both are the latter here.
        let processed = apply_preprocessors(input);
        if processed.is_empty() {
            return Ok(Container::default());
        }
        let processed = py_strip(&processed).to_string();
        if let Some(c) = self.st.parse_cache.get(&processed) {
            return Ok(c.clone());
        }
        let units = helper_from_string(&processed)?;
        if !units.scale.is_one() {
            return Err(PyErr::new(
                "ValueError",
                "Unit expression cannot have a scaling factor.",
            )
            .into());
        }
        let many = units.units.len() > 1;
        let mut ret = Container::default();
        for (name, value) in &units.units {
            let mut cname = self.get_name(name)?;
            if cname.is_empty() {
                continue;
            }
            if many || !value.is_one() {
                let def = self.lookup_known(&cname)?;
                if !(def.is_multiplicative() || def.is_logarithmic()) {
                    cname = format!("delta_{cname}");
                }
            }
            ret = ret.add(&cname, value)?;
        }
        if self.st.parse_cache.len() < 4096 {
            self.st.parse_cache.insert(processed, ret.clone());
        }
        Ok(ret)
    }

    fn dim_reference(&self, key: &str) -> PyResult<Option<Container>> {
        let table = self.dims_table();
        match table.binary_search_by(|(k, _)| k.as_bytes().cmp(key.as_bytes())) {
            Ok(i) => Ok(table[i]
                .1
                .map(|r| Container(r.iter().map(|(k, v)| ((*k).to_string(), v.num())).collect()))),
            Err(_) => Err(PyErr::new(
                "ValueError",
                format!("{key} is not defined as dimension in the pint UnitRegistry"),
            )),
        }
    }

    fn dims_recurse(
        &mut self,
        r: &Container,
        exp: &Num,
        acc: &mut Vec<(String, Num)>,
    ) -> PyResult<()> {
        for (key, v) in &r.0 {
            let exp2 = exp.mul(v)?;
            if key.starts_with('[') && key.ends_with(']') {
                match self.dim_reference(key)? {
                    Some(derived) => self.dims_recurse(&derived, &exp2, acc)?,
                    None => accumulate(acc, key, &exp2)?,
                }
            } else {
                let name = self.get_name(key)?;
                if name.is_empty() {
                    continue;
                }
                if let Some(reference) = self.lookup_known(&name)?.reference() {
                    self.dims_recurse(&reference, &exp2, acc)?;
                }
            }
        }
        Ok(())
    }

    /// `_get_dimensionality(units)`.
    pub fn dimensionality(&mut self, units: &Container) -> PyResult<Container> {
        if units.is_empty() {
            return Ok(Container::default());
        }
        let key = units.key();
        if let Some(d) = key.as_ref().and_then(|k| self.st.dim_cache.get(k)) {
            return Ok(d.clone());
        }
        let mut acc = Vec::new();
        self.dims_recurse(units, &Num::int(1), &mut acc)?;
        acc.retain(|(k, _)| k != "[]");
        let dims = Container(
            acc.into_iter()
                .map(|(k, v)| (k, clean_exponent(v)))
                .filter(|(_, v)| !v.is_zero())
                .collect(),
        );
        if let Some(k) = key {
            self.st.dim_cache.insert(k, dims.clone());
        }
        Ok(dims)
    }

    fn root_recurse(
        &mut self,
        r: &Container,
        exp: &Num,
        acc: &mut Vec<(String, Num)>,
        fraction: &mut Fraction,
    ) -> PyResult<()> {
        for (key, v) in &r.0 {
            let exp2 = exp.mul(v)?;
            let key = self.get_name(key)?;
            if key.is_empty() {
                continue;
            }
            let def = self.lookup_known(&key)?;
            if def.is_base() {
                accumulate(acc, &key, &exp2)?;
                continue;
            }
            let scale = def.scale();
            let fkey = if scale.is_nan() {
                FKey::Nan(key.clone())
            } else {
                FKey::Scale(scale)
            };
            if exp2.is_negative()? {
                let side = &mut fraction.den;
                let old = take_entry(side, &fkey);
                let new = old.sub(&exp2)?;
                put_entry(side, fkey, new);
            } else {
                let side = &mut fraction.num;
                let old = take_entry(side, &fkey);
                let new = old.add(&exp2)?;
                put_entry(side, fkey, new);
            }
            if let Some(reference) = def.reference() {
                self.root_recurse(&reference, &exp2, acc, fraction)?;
            }
        }
        Ok(())
    }

    /// `_get_root_units(units)`: the factor (`None` if a root unit is not
    /// multiplicative) and the root units.
    pub fn root_units(&mut self, units: &Container) -> FResult<(Option<Num>, Container)> {
        if units.is_empty() {
            return Ok((Some(Num::int(1)), Container::default()));
        }
        let key = units.key();
        if let Some(r) = key.as_ref().and_then(|k| self.st.root_cache.get(k)) {
            return Ok(r.clone());
        }
        let mut acc = Vec::new();
        let mut fraction = Fraction::default();
        self.root_recurse(units, &Num::int(1), &mut acc, &mut fraction)?;
        fraction.cancel()?;
        let mut factor = Num::int(1);
        for (k, e) in &fraction.num {
            if e.is_zero() {
                continue;
            }
            factor = match k {
                FKey::Nan(_) => Num::Float(f64::NAN),
                FKey::Scale(s) => factor.mul(&s.pow(e)?)?,
            };
        }
        for (k, e) in &fraction.den {
            if e.is_zero() {
                continue;
            }
            factor = match k {
                FKey::Nan(_) => Num::Float(f64::NAN),
                FKey::Scale(s) => factor.mul(&s.pow(&e.neg()?)?)?,
            };
        }
        let roots = Container(acc.into_iter().filter(|(_, v)| !v.is_zero()).collect());
        let mut factor = Some(factor);
        for (u, _) in &roots.0 {
            if !self.lookup_known(u)?.is_multiplicative() {
                factor = None;
            }
        }
        if let Some(k) = key {
            self.st
                .root_cache
                .insert(k, (factor.clone(), roots.clone()));
        }
        Ok((factor, roots))
    }

    /// `_get_conversion_factor(src, dst)`: `Err(DimensionalityError)` when
    /// the dimensions differ.
    fn conversion_factor(&mut self, src: &Container, dst: &Container) -> FResult<Num> {
        let key = src.key().zip(dst.key());
        if let Some(f) = key.as_ref().and_then(|k| self.st.conv_cache.get(k)) {
            return Ok(f.clone());
        }
        let (sd, dd) = (self.dimensionality(src)?, self.dimensionality(dst)?);
        if !sd.py_eq(&dd) {
            return Err(dimensionality_error().into());
        }
        let (factor, _) = self.root_units(&src.combine(dst, true)?)?;
        let Some(factor) = factor else {
            return Err(PyErr::new(
                "TypeError",
                "unsupported operand type(s) for *: 'float' and 'NoneType'",
            )
            .into());
        };
        if let Some(k) = key {
            self.st.conv_cache.insert(k, factor.clone());
        }
        Ok(factor)
    }

    /// `_validate_and_extract(units)`: the one offset or logarithmic unit, if
    /// any (`Err` for the `ValueError`s pint turns into a
    /// `DimensionalityError`).
    fn validate_and_extract(&self, units: &Container) -> PyResult<Result<Option<String>, ()>> {
        let mut nonmult = Vec::new();
        for (u, e) in &units.0 {
            if !self.lookup_known(u)?.is_multiplicative() {
                nonmult.push((u.clone(), e.clone()));
            }
        }
        match nonmult.as_slice() {
            [] => Ok(Ok(None)),
            [(u, e)] => {
                if !e.is_one() || units.len() > 1 {
                    Ok(Err(()))
                } else {
                    Ok(Ok(Some(u.clone())))
                }
            }
            _ => Ok(Err(())),
        }
    }

    /// `_add_ref_of_log_or_offset_unit(unit, all_units)`: a logarithmic unit
    /// with a reference adds the last unit of it; any other offset or
    /// logarithmic unit is replaced by its reference.
    fn add_ref(&self, unit: &str, all: Container) -> PyResult<Container> {
        let def = self.lookup_known(unit)?;
        let reference = def.reference().unwrap_or_default();
        if def.is_logarithmic()
            && let Some((u, e)) = reference.0.last()
        {
            return all.add(u, e);
        }
        if !def.is_multiplicative() {
            return Ok(reference);
        }
        Ok(all)
    }

    /// What `convert(value, src, dst)` does, as far as it does not depend on
    /// the value: the identity, a factor, or the steps of a conversion with an
    /// offset or logarithmic unit, once its checks have passed.
    pub fn plan_convert(&mut self, src: &Container, dst: &Container) -> FResult<ConvPlan> {
        if src.py_eq(dst) {
            return Ok(ConvPlan::Identity);
        }
        let dim_err = || Failure::Raised(dimensionality_error());
        let src_offset = self.validate_and_extract(src)?.map_err(|()| dim_err())?;
        let dst_offset = self.validate_and_extract(dst)?.map_err(|()| dim_err())?;
        if src_offset.is_none() && dst_offset.is_none() {
            let factor = self.conversion_factor(src, dst)?;
            // `float * int` converts the int to a float first.
            return Ok(ConvPlan::Factor(factor.to_f64()));
        }
        let (sd, dd) = (self.dimensionality(src)?, self.dimensionality(dst)?);
        if !sd.py_eq(&dd) {
            return Err(dim_err());
        }
        let (mut src, mut dst) = (src.clone(), dst.clone());
        let delta = |c: &Container| c.0.iter().any(|(k, _)| k.starts_with("delta_"));
        let mut steps = NonMultiplicative {
            to_reference: None,
            factor: Ok(Num::int(1)),
            from_reference: None,
        };
        if let Some(u) = &src_offset {
            if delta(&dst) {
                return Err(dim_err());
            }
            steps.to_reference = Some(self.lookup_known(u)?.conv());
            src = self.add_ref(u, src.remove(u))?;
        }
        if let Some(u) = &dst_offset {
            if delta(&src) {
                return Err(dim_err());
            }
            steps.from_reference = Some(self.lookup_known(u)?.conv());
            dst = self.add_ref(u, dst.remove(u))?;
        }
        steps.factor = self.conversion_factor(&src, &dst);
        Ok(ConvPlan::NonMultiplicative(steps))
    }

    /// Whether every unit of `units` is multiplicative.
    pub fn non_multiplicative(&self, units: &Container) -> PyResult<bool> {
        for (u, _) in &units.0 {
            if !self.lookup_known(u)?.is_multiplicative() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The prefix and unit `simple_unit` was given, as ucumvert resolves them.
    pub fn simple_unit(prefix: &str, atom: &str) -> Option<&'static SimpleUnit> {
        tables::SIMPLE_UNITS
            .binary_search_by(|(p, a, _)| {
                p.as_bytes()
                    .cmp(prefix.as_bytes())
                    .then_with(|| a.as_bytes().cmp(atom.as_bytes()))
            })
            .ok()
            .map(|i| &tables::SIMPLE_UNITS[i].2)
    }

    /// The dimensionality of `units` with `equivalents` kept apart from moles
    /// (for the valence bridge): `[equivalents]` in place of its reference.
    pub fn dimensionality_with_equivalents(&mut self, units: &Container) -> PyResult<Container> {
        let mut plain = Container::default();
        let mut eq = Num::int(0);
        for (u, e) in &units.0 {
            if u == "equivalents" || self.is_prefixed_equivalents(u) {
                eq = eq.add(e)?;
            } else {
                plain.0.push((u.clone(), e.clone()));
            }
        }
        let mut dims = self.dimensionality(&plain)?;
        if !eq.is_zero() {
            dims.0.push(("[equivalents]".into(), eq));
        }
        Ok(dims)
    }

    fn is_prefixed_equivalents(&self, u: &str) -> bool {
        matches!(self.lookup(u), Some(Def::Prefixed(_, _, ref unit)) if unit == "equivalents")
    }
}

fn accumulate(acc: &mut Vec<(String, Num)>, key: &str, v: &Num) -> PyResult<()> {
    match acc.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = entry.1.add(v)?,
        None => acc.push((key.to_string(), Num::int(0).add(v)?)),
    }
    Ok(())
}

/// A key of `_get_root_units`' numerator and denominator: a converter scale,
/// or a NaN scale's own unit.
#[derive(Debug, Clone)]
enum FKey {
    Scale(Num),
    Nan(String),
}

impl FKey {
    fn same(&self, other: &FKey) -> bool {
        match (self, other) {
            (FKey::Scale(a), FKey::Scale(b)) => a.eq(b),
            (FKey::Nan(a), FKey::Nan(b)) => a == b,
            _ => false,
        }
    }
}

fn take_entry(side: &[(FKey, Num)], key: &FKey) -> Num {
    side.iter()
        .find(|(k, _)| k.same(key))
        .map_or(Num::int(0), |(_, v)| v.clone())
}

fn put_entry(side: &mut Vec<(FKey, Num)>, key: FKey, value: Num) {
    match side.iter_mut().find(|(k, _)| k.same(&key)) {
        Some(entry) => entry.1 = value,
        None => side.push((key, value)),
    }
}

#[derive(Default)]
struct Fraction {
    num: Vec<(FKey, Num)>,
    den: Vec<(FKey, Num)>,
}

impl Fraction {
    /// pint's cancellation of factors in both the numerator and the
    /// denominator.
    fn cancel(&mut self) -> FResult<()> {
        let mut rounds = 0;
        while self
            .num
            .iter()
            .any(|(k, _)| self.den.iter().any(|(d, _)| d.same(k)))
        {
            rounds += 1;
            if rounds > 64 {
                // Python loops for ever here (a NaN exponent never compares).
                return Err(Failure::Unsupported);
            }
            for i in 0..self.num.len() {
                let (nk, ne) = self.num[i].clone();
                if let Some(j) = self.den.iter().position(|(d, _)| d.same(&nk))
                    && matches!(ne.cmp(&self.den[j].1), Some(o) if o.is_ge())
                {
                    self.num[i].1 = self.num[i].1.sub(&self.den[j].1)?;
                    self.den.remove(j);
                }
            }
            for j in 0..self.den.len() {
                let (dk, de) = self.den[j].clone();
                if let Some(i) = self.num.iter().position(|(n, _)| n.same(&dk))
                    && matches!(de.cmp(&self.num[i].1), Some(o) if o.is_ge())
                {
                    self.den[j].1 = self.den[j].1.sub(&self.num[i].1)?;
                    self.num.remove(i);
                }
            }
        }
        Ok(())
    }
}

/// `math.log(x)`.
fn math_log(x: &Num) -> PyResult<f64> {
    let x = match x {
        Num::Complex(_) => {
            return Err(PyErr::new("TypeError", "must be real number, not complex"));
        }
        Num::Huge(false) => return Ok(f64::INFINITY),
        other => other.to_f64()?,
    };
    if x.is_nan() {
        return Ok(x);
    }
    if x <= 0.0 {
        return Err(PyErr::new("ValueError", "math domain error"));
    }
    Ok(x.ln())
}

/// `math.exp(x)`.
fn math_exp(x: &Num) -> PyResult<f64> {
    let x = x.to_f64()?;
    let r = x.exp();
    if r.is_infinite() && x.is_finite() {
        return Err(PyErr::new("OverflowError", "math range error"));
    }
    Ok(r)
}

fn to_reference(conv: Conv, value: &Num) -> PyResult<Num> {
    match conv {
        Conv::Scale(s) => value.mul(&s.num()),
        Conv::Offset(s, o) => value.mul(&s.num())?.add(&o.num()),
        Conv::Log(s, base, factor) => {
            let inner = Num::Float(math_log(&base.num())?).mul(&value.truediv(&factor.num())?)?;
            s.num().mul(&Num::Float(math_exp(&inner)?))
        }
    }
}

fn from_reference(conv: Conv, value: &Num) -> PyResult<Num> {
    match conv {
        Conv::Scale(s) => value.truediv(&s.num()),
        Conv::Offset(s, o) => value.sub(&o.num())?.truediv(&s.num()),
        Conv::Log(s, base, factor) => {
            let l = math_log(&value.truediv(&s.num())?)?;
            factor
                .num()
                .mul(&Num::Float(l))?
                .truediv(&Num::Float(math_log(&base.num())?))
        }
    }
}

/// `util._clean_exponent`: a float exponent within 1e-9 of a fraction with
/// a denominator up to 1000 becomes that fraction.
fn clean_exponent(v: Num) -> Num {
    let Num::Float(f) = v else {
        return v;
    };
    if !f.is_finite() {
        return v;
    }
    let (n, d) = exact_ratio(f);
    let (p, q) = limit_denominator(&n, &d, 1000);
    let Ok(Num::Float(nearby)) = Num::Int(p).truediv(&Num::Int(q)) else {
        return v;
    };
    if is_close(f, nearby) {
        Num::Float(nearby)
    } else {
        v
    }
}

/// `math.isclose(a, b, abs_tol=1e-9)`.
fn is_close(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    if a.is_infinite() || b.is_infinite() {
        return false;
    }
    let diff = (b - a).abs();
    diff <= (1e-9 * b).abs() || diff <= (1e-9 * a).abs() || diff <= 1e-9
}

/// `float.as_integer_ratio()`.
fn exact_ratio(f: f64) -> (BigInt, BigInt) {
    let bits = f.to_bits();
    let exp_bits = ((bits >> 52) & 0x7ff) as i64;
    let frac = bits & ((1u64 << 52) - 1);
    let (m, e) = if exp_bits == 0 {
        (frac, -1074)
    } else {
        (frac | (1 << 52), exp_bits - 1075)
    };
    let mut n = BigInt::from(m);
    if f.is_sign_negative() {
        n = -n;
    }
    if e >= 0 {
        (n << (e as usize), BigInt::from(1))
    } else {
        let mut d = BigInt::from(1) << ((-e) as usize);
        // Reduce.
        let g = num_integer::Integer::gcd(&n, &d);
        if !g.is_zero() {
            n /= &g;
            d /= &g;
        }
        (n, d)
    }
}

/// `Fraction(n, d).limit_denominator(max_d)` (CPython 3.13).
fn limit_denominator(n0: &BigInt, d0: &BigInt, max_d: i64) -> (BigInt, BigInt) {
    let max = BigInt::from(max_d);
    if *d0 <= max {
        return (n0.clone(), d0.clone());
    }
    let (mut p0, mut q0, mut p1, mut q1) = (
        BigInt::from(0),
        BigInt::from(1),
        BigInt::from(1),
        BigInt::from(0),
    );
    let (mut n, mut d) = (n0.clone(), d0.clone());
    loop {
        let a = num_integer::Integer::div_floor(&n, &d);
        let q2 = &q0 + &a * &q1;
        if q2 > max {
            break;
        }
        let new_p1 = &p0 + &a * &p1;
        p0 = p1;
        q0 = q1;
        p1 = new_p1;
        q1 = q2;
        let new_d = &n - &a * &d;
        n = d;
        d = new_d;
    }
    let k = num_integer::Integer::div_floor(&(&max - &q0), &q1);
    if BigInt::from(2) * &d * (&q0 + &k * &q1) <= *d0 {
        (p1, q1)
    } else {
        (&p0 + &k * &p1, &q0 + &k * &q1)
    }
}

impl Num {
    /// The value as an exact `f64`, if it is a finite real number.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Num::Int(_) | Num::Float(_) => self.to_f64().ok(),
            _ => None,
        }
    }
}
