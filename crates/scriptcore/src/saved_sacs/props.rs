//! A role a `Prop` node took stays the driver's own, whoever binds an object to it later.

use super::{PreviousLink, SavedDriver, Tgi};

/// What the scene made of a `Prop` node.
// Only the mounted world builds objects; plain tests have no factory.
#[cfg_attr(not(native_stubs), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PropOutcome {
    Created(u64),
    /// No mounted package has the definition under the key or its paired
    /// group. The node then creates nothing, leaves the role as it was and
    /// posts no event; the pass goes on.
    Absent,
    /// The scene could not build an object that exists.
    Refused,
}

/// The scene could not build a prop whose definition exists.
pub(super) struct Refused;

/// All mutation takes place during a single borrowed world update.
pub(crate) trait Scene {
    fn live(&self, guid: u64) -> bool;
    fn random(&mut self) -> f64;
    fn create_prop(&mut self, owner: u64, key: Tgi, override_name: Option<&str>) -> PropOutcome;
    fn retire_prop(&mut self, guid: u64);
    /// Whether `guid` is known to have no Animation component. The original
    /// skips a Play node on such an actor without starting or awaiting a clip.
    fn lacks_animation(&self, _guid: u64) -> bool {
        false
    }
    /// Whether `guid` has a SACS component.
    fn has_sacs(&self, _guid: u64) -> bool {
        false
    }
    /// Seconds of clips that a priority of `guid` still has to play.
    fn rest(&self, _guid: u64, _priority: u32) -> f32 {
        0.
    }
    /// Whether playback would find the clip. Without a catalog to ask, the graph
    /// still selects its primary key, and playback checks it again.
    fn has_clip(&self, _key: Tgi) -> bool {
        true
    }
}

// Only the clips of a mounted world name roles.
#[cfg_attr(not(native_stubs), allow(dead_code))]
impl SavedDriver {
    /// The object that holds a role now.
    pub(crate) fn role_object(&self, role: u32) -> Option<u64> {
        self.bindings
            .get(&role)
            .copied()
            .filter(|&object| object != 0)
    }

    /// Whether the driver destroys the object of this role itself.
    pub(crate) fn owns_role(&self, role: u32) -> bool {
        self.owned_props.contains(&role)
    }

    /// Takes the object out of a role the driver owns, to destroy it. The
    /// role stays owned.
    pub(crate) fn take_prop(&mut self, role: u32) -> Option<u64> {
        self.displace(role)
    }

    /// Keeps an effect a clip started. It goes with the driver, like a prop.
    pub(crate) fn keep_effect(&mut self, start: u32, object: u64) {
        self.bindings.insert(start, object);
        self.owned_props.insert(start);
    }

    #[cfg(test)]
    pub(crate) fn own_role(&mut self, role: u32) {
        self.owned_props.insert(role);
    }

    /// Binds a role the graph of a test does not declare.
    #[cfg(test)]
    pub(crate) fn bind_role(&mut self, role: u32, object: u64) {
        self.bindings.insert(role, object);
    }

    /// Only the last replaced link of a role is known.
    pub(crate) fn keep_link(&mut self, role: u32, link: PreviousLink) {
        self.previous_links.insert(role, link);
    }

    pub(crate) fn take_link(&mut self, role: u32) -> Option<PreviousLink> {
        self.previous_links.remove(&role)
    }
}

impl SavedDriver {
    /// The objects of every owned role, for a reset and for the end of the
    /// driver. The roles stay owned: nothing clears that mark at run time.
    pub(crate) fn take_props(&mut self) -> impl Iterator<Item = u64> + '_ {
        self.created_props.clear();
        let Self {
            owned_props,
            bindings,
            ..
        } = self;
        owned_props
            .iter()
            .filter_map(|actor| bindings.remove(actor))
            .filter(|&object| object != 0)
    }

    /// The object a role gives up when another one takes its place. An
    /// owned role destroys it, whoever bound it, and stays owned.
    pub(super) fn displace(&mut self, actor: u32) -> Option<u64> {
        self.created_props.remove(&actor);
        if !self.owned_props.contains(&actor) {
            return None;
        }
        self.bindings.remove(&actor).filter(|&object| object != 0)
    }

    /// The object a `Prop` node created in a role that enters a state anew.
    /// An object the caller bound to an owned role is not given up here.
    pub(super) fn release_created(&mut self, actor: u32) -> Option<u64> {
        if !self.created_props.remove(&actor) {
            return None;
        }
        self.bindings.remove(&actor).filter(|&object| object != 0)
    }
}

/// Staged props are visible to later nodes of this decision. An aborted
/// pass retires only the newly created objects, preserving existing roles.
pub(super) struct Props<'a> {
    scene: &'a mut dyn Scene,
    staged: Vec<(u32, u64)>,
    /// Roles a node took for the driver, with or without an object.
    claimed: Vec<u32>,
}

impl<'a> Props<'a> {
    pub(super) fn new(scene: &'a mut dyn Scene) -> Self {
        Self {
            scene,
            staged: Vec::new(),
            claimed: Vec::new(),
        }
    }

    fn binding(&self, driver: &SavedDriver, actor: u32) -> Option<u64> {
        self.staged
            .iter()
            .rev()
            .find_map(|&(role, object)| (role == actor).then_some(object))
            .or_else(|| driver.bindings.get(&actor).copied())
            .filter(|&object| object != 0)
    }

    pub(super) fn lacks_animation(&self, object: u64) -> bool {
        self.scene.lacks_animation(object)
    }

    pub(super) fn has_sacs(&self, object: u64) -> bool {
        self.scene.has_sacs(object)
    }

    pub(super) fn has_clip(&self, key: Tgi) -> bool {
        self.scene.has_clip(key)
    }

    pub(super) fn live_binding(&self, driver: &SavedDriver, actor: u32) -> Option<u64> {
        self.binding(driver, actor)
            .filter(|&object| self.scene.live(object))
    }

    pub(super) fn bind(
        &mut self,
        driver: &SavedDriver,
        owner: u32,
        actor: u32,
        parameter: Option<u32>,
        resource: Tgi,
    ) -> Result<(), Refused> {
        if !driver.has_actor(actor)
            || driver.bindings.get(&actor).is_some_and(|&guid| guid != 0)
                && !driver.owned_props.contains(&actor)
        {
            return Ok(());
        }
        // The node marks a role it may fill as owned before it looks the
        // definition up, so the mark stays when nothing is created.
        self.claimed.push(actor);
        let owner = self.live_binding(driver, owner).unwrap_or(0);
        let name = parameter.and_then(|id| driver.text_parameters.get(&id).map(String::as_str));
        match self.scene.create_prop(owner, resource, name) {
            PropOutcome::Created(guid) => self.staged.push((actor, guid)),
            PropOutcome::Absent => {}
            PropOutcome::Refused => return Err(Refused),
        }
        Ok(())
    }

    pub(super) fn commit(mut self, driver: &mut SavedDriver) {
        driver.owned_props.extend(self.claimed.drain(..));
        for (actor, guid) in self.staged.drain(..) {
            if let Some(old) = driver.displace(actor) {
                self.scene.retire_prop(old);
            }
            driver.remember_walker(actor);
            driver.bindings.insert(actor, guid);
            driver.created_props.insert(actor);
        }
    }
}

impl Drop for Props<'_> {
    fn drop(&mut self) {
        for (_, object) in self.staged.drain(..) {
            self.scene.retire_prop(object);
        }
    }
}

/// Existing track-only tests supply a reader with no object factory.
#[cfg(test)]
impl<L: Fn(u64) -> bool, R: FnMut() -> f64> Scene for (L, R) {
    fn live(&self, guid: u64) -> bool {
        self.0(guid)
    }
    fn random(&mut self) -> f64 {
        self.1()
    }
    fn create_prop(&mut self, _: u64, _: Tgi, _: Option<&str>) -> PropOutcome {
        unreachable!("no object factory in a track-only test")
    }
    fn retire_prop(&mut self, _: u64) {
        unreachable!("no owned objects in a track-only test")
    }
}

#[cfg(test)]
mod tests {
    use super::super::{request::Frame, tests::fixture, DriverSource, SavedDriver};
    use oh_formats::save_native::sacs::State;
    use std::sync::Arc;

    /// The saved driver with role 22 saved under `version` and `object`.
    fn restored(version: u16, object: u64) -> SavedDriver {
        let source = fixture().unwrap();
        let DriverSource::Saved(mut saved) = source.source else {
            unreachable!()
        };
        saved.actors[0].version = version;
        saved.actors[0].object = object;
        SavedDriver::new(saved, source.graph).unwrap()
    }

    #[test]
    fn saved_ownership_is_independent_of_mirroring_and_releases_each_prop_once() {
        let mut driver = restored(3, 801);
        driver.set_actor(23, 802);
        assert_eq!(driver.take_props().collect::<Vec<_>>(), [801]);
        assert!(driver.take_props().next().is_none());
        assert_eq!(driver.bindings[&23], 802);
        assert!(driver.mirrored.contains(&22));
    }

    #[test]
    fn binding_an_owned_role_destroys_each_object_it_displaces() {
        let mut driver = restored(1, 801);
        assert_eq!(driver.set_actor(22, 802), Some(801));
        // The caller's object took an owned role, so it is a prop as well.
        assert_eq!(driver.set_actor(22, 803), Some(802));
        assert_eq!(driver.set_actor(22, 803), None);
        assert_eq!(driver.set_actor(22, 0), Some(803));
        assert_eq!(driver.set_actor(22, 0), None);
    }

    #[test]
    fn ownership_saved_on_an_empty_role_is_restored() {
        let mut driver = restored(1, 0);
        assert_eq!(driver.set_actor(22, 802), None);
        assert_eq!(driver.set_actor(22, 0), Some(802));
    }

    #[test]
    #[cfg(native_stubs)]
    fn ownership_of_an_empty_role_is_saved() {
        let driver = restored(1, 0);
        let saved = driver.persisted(|_| None).unwrap();
        assert_eq!(
            (saved.actors[0].version & 1, saved.actors[0].object),
            (1, 0)
        );
    }

    #[test]
    fn a_reset_destroys_owned_objects_and_leaves_the_roles_owned() {
        let mut driver = restored(1, 801);
        driver.set_actor(23, 900);
        let mut frame = Frame::default();
        assert_eq!(driver.request(22, 0x6629_5bc8, 0, &mut frame), 0);
        assert_eq!(frame.retired_props, [801]);
        assert_eq!(driver.set_actor(22, 802), None);
        assert_eq!(driver.set_actor(22, 0), Some(802));
        // Role 23 was never a prop role.
        assert_eq!(driver.set_actor(23, 0), None);
    }

    #[test]
    fn entering_a_state_releases_a_created_prop_but_not_a_bound_object() {
        let mut driver = restored(1, 801);
        let empty = State {
            flags: 0,
            successors: Vec::new(),
            overlay: 0,
            roots: Vec::new(),
            nodes: Default::default(),
        };
        Arc::get_mut(&mut driver.graph)
            .unwrap()
            .transitions
            .insert(1, empty);
        let mut frame = Frame::default();
        assert!(driver.enter(22, 1, &mut frame).is_ok());
        assert_eq!(frame.retired_props, [801]);
        let release = crate::saved_sacs::EnterRelease {
            actor: 22,
            object: 801,
            state: 1,
        };
        assert_eq!(frame.enter_releases, [release]);
        assert_eq!(driver.set_actor(22, 802), None);
        let mut frame = Frame::default();
        assert!(driver.enter(22, 1, &mut frame).is_ok());
        assert!(frame.retired_props.is_empty());
        assert!(frame.enter_releases.is_empty());
        assert_eq!(driver.bindings[&22], 802);
    }
}
