mod arena;
mod bombers;

use crustank_pilot::{
    ACTIONS, DECISION_TICKS,
    observation::OBSERVATION,
    outlook::{NUMBERS, OUTLOOK, PLANES, WINDOW},
};
use numpy::{PyArray1, PyArray2, PyArrayMethods, PyReadonlyArray1, PyUntypedArrayMethods};
use pyo3::{exceptions::PyValueError, prelude::*};

use crate::arena::{Arenas, DISCOUNT, Frame, Plan, Report, Role, WORLD_TILES};

type Step<'py> = (
    Bound<'py, PyArray2<f32>>,
    Bound<'py, PyArray1<f32>>,
    Bound<'py, PyArray1<u8>>,
    Bound<'py, PyArray1<bool>>,
    Bound<'py, PyArray1<bool>>,
    Bound<'py, PyArray1<bool>>,
);

type Shot<'py> = (Bound<'py, PyArray1<u8>>, Vec<[i32; 4]>, Vec<[i32; 2]>);

#[pyclass(name = "Arenas")]
struct PyArenas(Arenas);

#[pymethods]
impl PyArenas {
    #[new]
    #[pyo3(signature = (plans, seed = 0, death = 1.0))]
    fn new(plans: Vec<(i32, Vec<String>)>, seed: u64, death: f32) -> PyResult<Self> {
        if plans.is_empty() {
            return Err(PyValueError::new_err("need at least one arena"));
        }
        let plans = plans
            .iter()
            .map(|(size, roles)| plan(*size, roles))
            .collect::<PyResult<Vec<Plan>>>()?;
        Ok(Self(Arenas::new(plans, seed, death)))
    }

    fn observations<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyArray2<f32>>> {
        PyArray1::from_vec(py, self.0.observations()).reshape([self.0.outside(), OBSERVATION])
    }

    fn step<'py>(
        &mut self,
        py: Python<'py>,
        actions: PyReadonlyArray1<'py, u8>,
    ) -> PyResult<Step<'py>> {
        if actions.len() != self.0.outside() {
            return Err(PyValueError::new_err(format!(
                "need {} actions, got {}",
                self.0.outside(),
                actions.len()
            )));
        }
        let actions = actions.as_slice()?;
        if let Some(wrong) = actions.iter().find(|&&action| action >= ACTIONS) {
            return Err(PyValueError::new_err(format!(
                "action must be below {ACTIONS}, got {wrong}"
            )));
        }

        let reports = self.0.step(actions);
        Ok((
            self.observations(py)?,
            PyArray1::from_iter(py, reports.iter().map(|one| one.reward)),
            PyArray1::from_iter(py, reports.iter().map(|one| one.kills)),
            flags(py, &reports, |one| one.alive),
            flags(py, &reports, |one| one.died),
            flags(py, &reports, |one| one.steered),
        ))
    }

    fn refresh<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyArray2<f32>>> {
        self.0.refresh();
        self.observations(py)
    }

    fn start_film(&mut self) {
        self.0.start_film();
    }

    fn film<'py>(&self, py: Python<'py>) -> Vec<Vec<Shot<'py>>> {
        self.0
            .film()
            .map(|film| film.iter().map(|frame| shot(py, frame)).collect())
            .collect()
    }

    fn totals<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyArray2<u32>>> {
        let totals = self.0.totals();
        PyArray1::from_slice(py, totals.as_flattened()).reshape([totals.len(), 2])
    }
}

#[pyclass(name = "BomberArenas")]
struct PyBomberArenas(bombers::Arenas);

#[pymethods]
impl PyBomberArenas {
    #[new]
    #[pyo3(signature = (plans, seed = 0, death = 1.0))]
    fn new(plans: Vec<(i32, Vec<String>)>, seed: u64, death: f32) -> PyResult<Self> {
        let plans = plans
            .iter()
            .map(|(size, roles)| bomber_plan(*size, roles))
            .collect::<PyResult<Vec<bombers::Plan>>>()?;
        Ok(Self(bombers::Arenas::new(plans, seed, death)))
    }

    fn observations<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyArray2<f32>>> {
        let all = py.detach(|| self.0.observations());
        PyArray1::from_vec(py, all).reshape([self.0.outside(), OUTLOOK])
    }

    fn advice<'py>(&mut self, py: Python<'py>) -> Bound<'py, PyArray1<u8>> {
        let advice = py.detach(|| self.0.advice());
        PyArray1::from_vec(py, advice)
    }

    fn step<'py>(
        &mut self,
        py: Python<'py>,
        actions: PyReadonlyArray1<'py, u8>,
    ) -> PyResult<Step<'py>> {
        let actions = actions.as_slice()?.to_vec();
        if actions.len() != self.0.outside() || actions.iter().any(|&action| action >= ACTIONS) {
            return Err(PyValueError::new_err(format!(
                "need {} actions below {ACTIONS}",
                self.0.outside()
            )));
        }
        let reports = py.detach(|| self.0.step(&actions));
        let flags =
            |flag: fn(&bombers::Report) -> bool| PyArray1::from_iter(py, reports.iter().map(flag));
        Ok((
            self.observations(py)?,
            PyArray1::from_iter(py, reports.iter().map(|one| one.reward)),
            PyArray1::from_iter(py, reports.iter().map(|one| one.kills)),
            flags(|one| one.alive),
            flags(|one| one.died),
            flags(|one| one.steered),
        ))
    }

    fn refresh<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyArray2<f32>>> {
        self.0.refresh();
        self.observations(py)
    }

    fn totals<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyArray2<u32>>> {
        let totals = self.0.totals();
        PyArray1::from_slice(py, totals.as_flattened()).reshape([totals.len(), 3])
    }
}

fn bomber_plan(size: i32, roles: &[String]) -> PyResult<bombers::Plan> {
    if roles.is_empty() || !WORLD_TILES.contains(&size) {
        return Err(PyValueError::new_err(format!(
            "arena needs bombers and {WORLD_TILES:?} tiles"
        )));
    }
    let roles = roles.iter().map(|name| {
        bombers::Role::parse(name).ok_or_else(|| {
            PyValueError::new_err(format!(
                "role must be outside, still, wanderer or planner, got {name}"
            ))
        })
    });
    Ok(bombers::Plan {
        size,
        roles: roles.collect::<PyResult<_>>()?,
    })
}

fn shot<'py>(py: Python<'py>, frame: &Frame) -> Shot<'py> {
    (
        PyArray1::from_slice(py, &frame.tiles),
        frame.tanks.clone(),
        frame.bullets.clone(),
    )
}

fn flags<'py>(
    py: Python<'py>,
    reports: &[Report],
    flag: impl Fn(&Report) -> bool,
) -> Bound<'py, PyArray1<bool>> {
    PyArray1::from_iter(py, reports.iter().map(flag))
}

fn plan(size: i32, roles: &[String]) -> PyResult<Plan> {
    if roles.is_empty() || !WORLD_TILES.contains(&size) {
        return Err(PyValueError::new_err(format!(
            "arena needs tanks and {WORLD_TILES:?} tiles, got {} tanks on {size} tiles",
            roles.len()
        )));
    }
    let roles = roles
        .iter()
        .map(|name| {
            Role::parse(name).ok_or_else(|| {
                PyValueError::new_err(format!(
                    "role must be outside, still, wanderer or hunter, got {name}"
                ))
            })
        })
        .collect::<PyResult<Vec<Role>>>()?;
    Ok(Plan { size, roles })
}

#[pymodule]
fn crustank(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("ACTIONS", ACTIONS)?;
    module.add("OBSERVATION", OBSERVATION)?;
    module.add("DECISION_TICKS", DECISION_TICKS)?;
    module.add("DISCOUNT", DISCOUNT)?;
    module.add("OUTLOOK", OUTLOOK)?;
    module.add("PLANES", PLANES)?;
    module.add("WINDOW", WINDOW)?;
    module.add("NUMBERS", NUMBERS)?;
    module.add("NO_ADVICE", bombers::NO_ADVICE)?;
    module.add_class::<PyArenas>()?;
    module.add_class::<PyBomberArenas>()
}
