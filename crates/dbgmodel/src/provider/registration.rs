use std::cell::Cell;

use crate::Error;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Inactive,
    Active,
    Removing,
}

#[derive(Default)]
pub(super) struct Registration(Cell<State>);

impl Registration {
    pub(super) fn is_outstanding(&self) -> bool {
        self.0.get() != State::Inactive
    }

    pub(super) fn activate(&self) {
        self.0.set(State::Active);
    }

    pub(super) fn remove(&self, remove: impl FnOnce() -> Result<(), Error>) -> Result<(), Error> {
        match self.0.get() {
            State::Inactive => return Ok(()),
            State::Removing => return Err(Error::failed("model removal is already in progress")),
            State::Active => self.0.set(State::Removing),
        }
        let result = remove();
        self.0.set(if result.is_ok() {
            State::Inactive
        } else {
            State::Active
        });
        result
    }
}

pub(super) struct Registrations(Box<[Registration]>);

impl Registrations {
    pub(super) fn new(count: usize) -> Self {
        Self((0..count).map(|_| Registration::default()).collect())
    }

    pub(super) fn is_outstanding(&self) -> bool {
        self.0.iter().any(Registration::is_outstanding)
    }

    pub(super) fn register(
        &self,
        register: impl Fn(usize) -> Result<(), Error>,
        unregister: impl Fn(usize) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut added: Vec<usize> = Vec::new();
        for (index, entry) in self.0.iter().enumerate() {
            if entry.is_outstanding() {
                continue;
            }
            if let Err(mut error) = register(index) {
                for index in added.into_iter().rev() {
                    if let Err(cleanup) = self.0[index].remove(|| unregister(index)) {
                        error.append_context(format_args!("rollback failed: {cleanup}"));
                    }
                }
                return Err(error);
            }
            entry.activate();
            added.push(index);
        }
        Ok(())
    }

    pub(super) fn unregister(
        &self,
        mut unregister: impl FnMut(usize) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut error: Option<Error> = None;
        for (index, entry) in self.0.iter().enumerate().rev() {
            if let Err(failure) = entry.remove(|| unregister(index)) {
                if let Some(error) = &mut error {
                    error.append_context(failure);
                } else {
                    error = Some(failure);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_named_removal_can_be_retried() {
        let registration = Registration::default();
        registration.activate();
        assert!(registration.remove(|| Err(Error::failed("busy"))).is_err());
        assert!(registration.is_outstanding());
        registration.remove(|| Ok(())).unwrap();
        registration.remove(|| panic!("already removed")).unwrap();
    }

    #[test]
    fn rollback_reports_failures_and_leaves_only_outstanding_entries() {
        let registrations = Registrations::new(3);
        let result = registrations.register(
            |index| {
                if index == 2 {
                    Err(Error::failed("registration failed"))
                } else {
                    Ok(())
                }
            },
            |index| {
                if index == 0 {
                    Err(Error::failed("still attached"))
                } else {
                    Ok(())
                }
            },
        );
        let error = result.unwrap_err();
        assert!(error.message().contains("registration failed"));
        assert!(error.message().contains("rollback failed: still attached"));
        let mut removed = Vec::new();
        registrations
            .unregister(|index| {
                removed.push(index);
                Ok(())
            })
            .unwrap();
        assert_eq!(removed, [0]);
    }

    #[test]
    fn removal_attempts_remaining_entries_even_after_failure() {
        let registrations = Registrations::new(2);
        registrations
            .register(|_| Ok(()), |_| unreachable!())
            .unwrap();
        assert!(registrations
            .unregister(|index| {
                if index == 1 {
                    Err(Error::failed("busy"))
                } else {
                    Ok(())
                }
            })
            .is_err());
        registrations
            .unregister(|index| {
                assert_eq!(index, 1);
                Ok(())
            })
            .unwrap();
    }
}
