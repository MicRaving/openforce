// SPDX-License-Identifier: GPL-3.0-or-later
//! The economy's working sounds: the `work_*` cues of `DrwSound.lua`, one per kind of labour
//! (`docs/spec/SOUND-01.md` SOUND-01-6). Each cue carries its own `Volume`/`FallOffMin`/
//! `FallOffMax`, so it plays at the worker's place through the same script-cue path as the
//! battle cues.

/// One kind of work a worker's stroke makes audible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WorkCue {
    /// `work_cut_tree`: a woodcutter's axe.
    CutTree,
    /// `work_cut_stone`: a stonemason's chisel.
    CutStone,
    /// `work_get_ore`: a pick on an ore deposit.
    GetOre,
    /// `work_get_iron`: a pick on an iron deposit.
    GetIron,
    /// `work_get_bronze`: a pick on a bronze deposit.
    GetBronze,
    /// `work_get_coal`: a pick on a coal deposit.
    GetCoal,
    /// `work_get_food`: the berry bush, the field or the fishing rod.
    GetFood,
    /// `work_build`: a builder's stroke on a site.
    Build,
    /// `work_smithhammer`: the smith's hammer.
    Smith,
    /// `work_smithhold`: the tongs at the forge.
    SmithHold,
    /// `work_cattlebreeding`: the cattle breeder at the herd.
    Cattle,
    /// `work_johnthefisherman`: the fisher's line.
    Fisherman,
}

impl WorkCue {
    /// The cue name in `DrwSound.lua`'s `Data` table.
    pub fn cue(self) -> &'static str {
        match self {
            WorkCue::CutTree => "work_cut_tree",
            WorkCue::CutStone => "work_cut_stone",
            WorkCue::GetOre => "work_get_ore",
            WorkCue::GetIron => "work_get_iron",
            WorkCue::GetBronze => "work_get_bronze",
            WorkCue::GetCoal => "work_get_coal",
            WorkCue::GetFood => "work_get_food",
            WorkCue::Build => "work_build",
            WorkCue::Smith => "work_smithhammer",
            WorkCue::SmithHold => "work_smithhold",
            WorkCue::Cattle => "work_cattlebreeding",
            WorkCue::Fisherman => "work_johnthefisherman",
        }
    }

    /// Every cue, in declaration order.
    pub const ALL: [WorkCue; 12] = [
        WorkCue::CutTree,
        WorkCue::CutStone,
        WorkCue::GetOre,
        WorkCue::GetIron,
        WorkCue::GetBronze,
        WorkCue::GetCoal,
        WorkCue::GetFood,
        WorkCue::Build,
        WorkCue::Smith,
        WorkCue::SmithHold,
        WorkCue::Cattle,
        WorkCue::Fisherman,
    ];

    /// The `length` a figure library gives this cue's sound range, in seconds
    /// (`object_figure_init.lua:404-410`): the row's `sound = {name = ..., offset = ...,
    /// length = ...}` plays its sample on `[offset, offset + length]` of the clip, and a looped
    /// movie (`mode = kDrwPlayLooped`) repeats that range, so the cue sounds again every
    /// `length` seconds while the job lasts (`SOUND-01-25`).
    ///
    /// The shipped lengths are the smith's two variants (5.8 s hold, 7 s hammer), the cattle
    /// breeder's 8.2 s and the food store's 1.4 s. `None` for a cue no library gives a range
    /// (the builder's `work_build` is a bare name, the gather strokes are their job's own edge).
    pub fn sound_range(self) -> Option<f32> {
        match self {
            WorkCue::Smith => Some(7.0),
            WorkCue::SmithHold => Some(5.8),
            WorkCue::Cattle => Some(8.2),
            WorkCue::GetFood => Some(1.4),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smith's two strokes are one animation-variant pair with the library's own lengths
    /// (`object_figure_init.lua:405-408`: `smithhold` 5.8 s, `smithhammer` 7 s, both offset 0),
    /// so the cue repeats at that length while the job's clip loops - not at a fixed one second.
    #[test]
    fn the_smith_strokes_keep_the_libraries_sound_ranges() {
        assert_eq!(WorkCue::Smith.sound_range(), Some(7.0));
        assert_eq!(WorkCue::SmithHold.sound_range(), Some(5.8));
        assert_eq!(WorkCue::Cattle.sound_range(), Some(8.2));
        assert_eq!(WorkCue::GetFood.sound_range(), Some(1.4));
        // A job whose row carries a bare name (the builder) or no row at all has no range.
        assert_eq!(WorkCue::Build.sound_range(), None);
        assert_eq!(WorkCue::CutTree.sound_range(), None);
        // The hammer's stroke is the longer one.
        assert!(WorkCue::Smith.sound_range() > WorkCue::SmithHold.sound_range());
    }
}
