// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sandboxed WebAssembly drivers (DESIGN.md section 11, phase 2).
//!
//! The runtime is `wasmi`, an interpreter under MIT OR Apache-2.0. Wasmtime is not used: the
//! project policy rejects it as a default dependency.
//!
//! Sandbox rules:
//! * A module must have **no imports**. It gets no host functions, so it has no filesystem,
//!   network, clock, or process access by construction. Any import is refused before the module
//!   is instantiated.
//! * The driver exports `step: (f32) -> f32`. It is called in a fresh instance each time, so a
//!   driver keeps no state between steps and every run is reproducible.
//! * Each run gets a fuel budget. Running out of fuel is an error.
//! * A non-finite result is refused, the same rule NDR-IR applies to writes.

use wasmi::{Config, Engine, ExternType, Linker, Module, Store, TypedFunc};

/// Name of the exported entry point.
pub const ENTRY: &str = "step";

/// Why a module is refused or a run fails.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum WasmError {
    /// The bytes are not a valid module.
    #[error("cannot compile WebAssembly module: {0}")]
    Compile(String),
    /// The module imports something. Sandboxed drivers take no imports.
    #[error("module imports `{module}::{name}`; sandboxed drivers may not import anything")]
    ImportsNotAllowed {
        /// Import module name.
        module: String,
        /// Import field name.
        name: String,
    },
    /// The module has no `step` export.
    #[error("module does not export `{ENTRY}`")]
    MissingEntry,
    /// `step` exists but does not have the signature `(f32) -> f32`.
    #[error("`{ENTRY}` must have type (f32) -> f32")]
    BadSignature,
    /// The run used up its fuel budget.
    #[error("fuel exhausted after the {0}-unit budget")]
    OutOfFuel(u64),
    /// The module trapped.
    #[error("driver trapped: {0}")]
    Trap(String),
    /// The driver returned NaN or infinity.
    #[error("driver returned a non-finite value")]
    NonFinite,
}

/// A validated driver module, ready to run.
pub struct SandboxedDriver {
    engine: Engine,
    module: Module,
}

/// The outcome of one run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepResult {
    /// The value `step` returned.
    pub value: f32,
    /// Fuel the run consumed.
    pub fuel_used: u64,
}

impl SandboxedDriver {
    /// Compile and check a module. Imports and a wrong `step` signature are refused here, before
    /// anything runs.
    pub fn load(bytes: &[u8]) -> Result<Self, WasmError> {
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, bytes).map_err(|e| WasmError::Compile(e.to_string()))?;

        // Report the first import. Any import at all is a refusal.
        if let Some(import) = module.imports().next() {
            return Err(WasmError::ImportsNotAllowed {
                module: import.module().to_owned(),
                name: import.name().to_owned(),
            });
        }
        let entry = module
            .exports()
            .find(|e| e.name() == ENTRY)
            .ok_or(WasmError::MissingEntry)?;
        match entry.ty() {
            ExternType::Func(func) => {
                let ok = func.params() == [wasmi::core::ValType::F32]
                    && func.results() == [wasmi::core::ValType::F32];
                if !ok {
                    return Err(WasmError::BadSignature);
                }
            }
            _ => return Err(WasmError::BadSignature),
        }
        Ok(Self { engine, module })
    }

    /// Run `step(input)` in a fresh instance with `fuel` units of budget.
    pub fn run_step(&self, input: f32, fuel: u64) -> Result<StepResult, WasmError> {
        let mut store = Store::new(&self.engine, ());
        store
            .set_fuel(fuel)
            .map_err(|e| WasmError::Trap(e.to_string()))?;
        let linker = Linker::<()>::new(&self.engine);
        let instance = linker
            .instantiate(&mut store, &self.module)
            .and_then(|pre| pre.start(&mut store))
            .map_err(|e| classify(e, fuel))?;
        let step: TypedFunc<f32, f32> = instance
            .get_typed_func(&store, ENTRY)
            .map_err(|_| WasmError::BadSignature)?;
        let value = step
            .call(&mut store, input)
            .map_err(|e| classify(e, fuel))?;
        if !value.is_finite() {
            return Err(WasmError::NonFinite);
        }
        let left = store
            .get_fuel()
            .map_err(|e| WasmError::Trap(e.to_string()))?;
        Ok(StepResult {
            value,
            fuel_used: fuel - left,
        })
    }
}

fn classify(error: wasmi::Error, budget: u64) -> WasmError {
    if error.as_trap_code() == Some(wasmi::core::TrapCode::OutOfFuel) {
        WasmError::OutOfFuel(budget)
    } else {
        WasmError::Trap(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(wat: &str) -> Vec<u8> {
        wat::parse_str(wat).unwrap()
    }

    const DOUBLE: &str = r#"(module
        (func (export "step") (param f32) (result f32)
            local.get 0
            f32.const 2.0
            f32.mul))"#;

    #[test]
    fn runs_a_step_and_reports_fuel() {
        let driver = SandboxedDriver::load(&module(DOUBLE)).unwrap();
        let r = driver.run_step(21.0, 1000).unwrap();
        assert_eq!(r.value, 42.0);
        assert!(r.fuel_used > 0 && r.fuel_used < 1000);
    }

    #[test]
    fn runs_are_independent_and_deterministic() {
        let driver = SandboxedDriver::load(&module(DOUBLE)).unwrap();
        let a = driver.run_step(3.5, 1000).unwrap();
        let b = driver.run_step(3.5, 1000).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn any_import_is_refused_before_running() {
        let with_import = r#"(module
            (import "env" "clock" (func $clock (result i64)))
            (func (export "step") (param f32) (result f32) local.get 0))"#;
        match SandboxedDriver::load(&module(with_import)) {
            Err(WasmError::ImportsNotAllowed { module, name }) => {
                assert_eq!(module, "env");
                assert_eq!(name, "clock");
            }
            other => panic!("expected import refusal, got {:?}", other.err()),
        }
    }

    #[test]
    fn missing_entry_and_wrong_signature_are_refused() {
        let no_entry = r#"(module (func (export "other") (param f32) (result f32) local.get 0))"#;
        assert_eq!(
            SandboxedDriver::load(&module(no_entry)).err(),
            Some(WasmError::MissingEntry)
        );
        let wrong = r#"(module (func (export "step") (param i32) (result i32) local.get 0))"#;
        assert_eq!(
            SandboxedDriver::load(&module(wrong)).err(),
            Some(WasmError::BadSignature)
        );
    }

    #[test]
    fn infinite_loops_run_out_of_fuel() {
        let spin = r#"(module
            (func (export "step") (param f32) (result f32)
                (loop $l (br $l))
                local.get 0))"#;
        let driver = SandboxedDriver::load(&module(spin)).unwrap();
        assert_eq!(
            driver.run_step(1.0, 5_000),
            Err(WasmError::OutOfFuel(5_000))
        );
    }

    #[test]
    fn non_finite_results_are_refused() {
        let nan = r#"(module
            (func (export "step") (param f32) (result f32)
                f32.const 0.0 f32.const 0.0 f32.div))"#;
        let driver = SandboxedDriver::load(&module(nan)).unwrap();
        assert_eq!(driver.run_step(1.0, 1000), Err(WasmError::NonFinite));
    }

    #[test]
    fn garbage_bytes_are_a_compile_error() {
        assert!(matches!(
            SandboxedDriver::load(b"not wasm"),
            Err(WasmError::Compile(_))
        ));
    }
}
