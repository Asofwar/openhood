//! A rig rebuild needs one poll to restart the CAS graph and one to show
//! the model. Do not keep the builder table locked while delivering events.

use std::sync::Arc;

use super::with;
use crate::saved_native_reader::sacs::cas_reset;

#[derive(Default)]
pub(super) enum Phase {
    #[default]
    Clean,
    Pending,
    Starting(Arc<()>),
    Primed,
}

impl Phase {
    pub(super) fn dirty(&self) -> bool {
        !matches!(self, Self::Clean)
    }

    pub(super) fn detach(&mut self) {
        if self.dirty() {
            *self = Self::Pending;
        }
    }
}

enum Action {
    Ready,
    Start {
        owner: u32,
        guid: u64,
        flags: u32,
        ticket: Arc<()>,
    },
    Reveal {
        owner: u32,
        guid: u64,
    },
}

pub(crate) fn reset(handle: u32) -> bool {
    let action = with(handle, |b| {
        let guid = b.object_id;
        let (owner, flags) = b.model.animation_target();
        match &b.animation {
            Phase::Clean => Some(Action::Ready),
            Phase::Starting(_) => None,
            Phase::Pending if guid == 0 => None,
            Phase::Pending => {
                let ticket = Arc::new(());
                b.animation = Phase::Starting(Arc::clone(&ticket));
                Some(Action::Start {
                    owner,
                    guid,
                    flags: flags.unwrap_or(b.age_gender_species),
                    ticket,
                })
            }
            Phase::Primed => {
                b.animation = Phase::Clean;
                Some(Action::Reveal { owner, guid })
            }
        }
    });
    match action {
        None => false,
        Some(Action::Ready) => true,
        Some(Action::Start {
            owner,
            guid,
            flags,
            ticket,
        }) => {
            let started = cas_reset::start(owner, guid, flags);
            with(handle, |b| {
                // An event can free or reattach the builder, or publish
                // another rig, while the previous graph is being updated.
                if matches!(&b.animation, Phase::Starting(current) if Arc::ptr_eq(current, &ticket))
                {
                    b.animation = if started {
                        Phase::Primed
                    } else {
                        Phase::Pending
                    };
                }
            });
            false
        }
        Some(Action::Reveal { owner, guid }) => {
            cas_reset::reveal(owner, guid);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_builder::{create, free, is_rig_dirty};

    #[test]
    fn missing_target_can_retry_and_a_new_target_cannot_reveal_an_old_pose() {
        let handle = create();
        assert!(reset(handle));
        with(handle, |builder| builder.animation = Phase::Pending);
        assert!(!reset(handle));
        assert!(is_rig_dirty(handle));
        with(handle, |builder| {
            builder.animation = Phase::Primed;
            builder.animation.detach();
        });
        assert!(!reset(handle));
        assert!(is_rig_dirty(handle));
        free(handle);
        assert!(!reset(handle));
    }
}
