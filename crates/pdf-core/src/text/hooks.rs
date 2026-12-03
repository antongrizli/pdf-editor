//! Test-only fault injection for text-edit verification (`test-hooks` feature). Release
//! builds never enable the feature, so none of this exists in them.

use std::cell::Cell;

use crate::{CoreError, CoreResult};

/// Faults to inject into the verification of a document's text edits.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextEditFaults {
    /// How many of the following verification attempts report that the written text did not
    /// read back (each attempt consumes one).
    pub read_back_failures: u32,
    /// Every verification attempt fails with an engine (`CoreError::Pdfium`) error.
    pub engine_error: bool,
}

/// The faults set for one document and how many candidates its edits verified since.
#[derive(Default)]
pub(crate) struct TextEditHooks {
    faults: Cell<TextEditFaults>,
    attempts: Cell<u32>,
}

impl TextEditHooks {
    pub(crate) fn set(&self, faults: TextEditFaults) {
        self.faults.set(faults);
        self.attempts.set(0);
    }

    pub(crate) fn attempts(&self) -> u32 {
        self.attempts.get()
    }

    /// Counts a candidate about to be verified, failing it when an engine error is set.
    pub(crate) fn begin_verification(&self) -> CoreResult<()> {
        self.attempts.set(self.attempts.get() + 1);
        if self.faults.get().engine_error {
            return Err(CoreError::Pdfium("injected engine fault".into()));
        }
        Ok(())
    }

    /// True when this attempt must report a read-back mismatch.
    pub(crate) fn take_read_back_failure(&self) -> bool {
        let mut faults = self.faults.get();
        if faults.read_back_failures == 0 {
            return false;
        }
        faults.read_back_failures -= 1;
        self.faults.set(faults);
        true
    }
}
