//! The user's own mascot (`muelle_config::MascotDesign`), drawn by the shared
//! renderer. The Dock's UI thread keeps the design in use; without one, what
//! asks for it draws Santa, as an unknown character does.
use std::cell::RefCell;

use muelle_config::MascotDesign;

thread_local! {
    static DESIGN: RefCell<Option<MascotDesign>> = const { RefCell::new(None) };
}

/// Uses `design` from now on; what is on screen is not redrawn.
pub fn set(design: Option<&MascotDesign>) {
    DESIGN.with_borrow_mut(|current| *current = design.cloned());
}

pub(super) fn with<T>(read: impl FnOnce(&MascotDesign) -> T) -> Option<T> {
    DESIGN.with_borrow(|design| design.as_ref().map(read))
}

#[cfg(test)]
mod tests {
    use muelle_config::MascotDesign;

    use super::super::{
        Character, Face,
        art::{cells, color, pose_image, workout_image},
        groove,
        workout::Rig,
    };

    const CAT: &str = include_str!("../../../../crates/muelle-config/src/mascot_design/cat.json");

    #[test]
    fn it_shares_the_renderers_colors_and_wears_and_lifts_like_the_others() -> Result<(), String> {
        let custom = Character::Custom;
        assert_eq!(cells(custom), cells(Character::Santa), "no design: Santa");
        let design = MascotDesign::from_text(CAT)?;
        for cell in *b"kepmbw." {
            assert_eq!(design.color(cell), color(cell));
        }
        super::set(Some(&design));
        assert_eq!(cells(custom), (26, 19));
        for face in Face::ALL {
            assert_eq!(pose_image(custom, face, true, 2).height, 38);
            assert_eq!(workout_image(custom, face, 1).width, 26);
        }
        let _ = groove::preview_strip(custom, 1);
        // The example is the built-in cat redrawn: so is what it holds.
        let (own, cat) = (
            Rig::new(custom, (260.0, 190.0), 500.0),
            Rig::new(Character::Cat, (260.0, 190.0), 500.0),
        );
        assert!((own.low - cat.low).abs() <= 10.0 && (own.high - cat.high).abs() <= 10.0);
        super::set(None);
        Ok(())
    }
}
