//! Prop roles belong to the driver, except when explicitly bound by a caller.

use super::{SavedDriver, Tgi};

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
}

impl SavedDriver {
    pub(crate) fn take_props(&mut self) -> impl Iterator<Item = u64> + '_ {
        std::mem::take(&mut self.owned_props)
            .into_iter()
            .filter_map(|actor| self.bindings.remove(&actor))
    }

    pub(super) fn release_role(&mut self, actor: u32) -> Option<u64> {
        if self.owned_props.remove(&actor) {
            return self.bindings.remove(&actor);
        }
        None
    }
}

/// Staged props are visible to later nodes of this decision. An aborted
/// pass retires only the newly created objects, preserving existing roles.
pub(super) struct Props<'a> {
    scene: &'a mut dyn Scene,
    staged: Vec<(u32, u64)>,
}

impl<'a> Props<'a> {
    pub(super) fn new(scene: &'a mut dyn Scene) -> Self {
        Self {
            scene,
            staged: Vec::new(),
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
        for (actor, guid) in self.staged.drain(..) {
            if let Some(old) = driver.release_role(actor) {
                self.scene.retire_prop(old);
            }
            driver.remember_walker(actor);
            driver.bindings.insert(actor, guid);
            driver.owned_props.insert(actor);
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
    use super::super::{tests::fixture, DriverSource, SavedDriver};

    #[test]
    fn saved_ownership_is_independent_of_mirroring_and_releases_each_prop_once() {
        let source = fixture().unwrap();
        let DriverSource::Saved(mut saved) = source.source else {
            unreachable!()
        };
        saved.actors[0].version = 3;
        let mut driver = SavedDriver::new(saved, source.graph).unwrap();
        driver.set_actor(23, 802);
        assert_eq!(driver.take_props().collect::<Vec<_>>(), [801]);
        assert!(driver.take_props().next().is_none());
        assert_eq!(driver.bindings[&23], 802);
        assert!(driver.mirrored.contains(&22));
    }
}
