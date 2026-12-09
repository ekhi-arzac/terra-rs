use super::{BTreeMap, ChestStack, Containers};
use terraria_protocol::CraftIngredient;

const GROUP_OFFSET: i32 = 1_000_000;

// Indices and item IDs from the 1.4.6.2 recipe group registration table.
const RECIPE_GROUPS: &[&[i32]] = &[
    &[2015, 2016, 2017],                               // Birds
    &[2156, 2157],                                     // Scorpions
    &[2018, 3563],                                     // Squirrels
    &[3192, 3193, 3194],                               // Bugs
    &[2122, 2123],                                     // Ducks
    &[1994, 1995, 1996, 1997, 1998, 1999, 2000, 2001], // Butterflies
    &[1992, 2004],                                     // Fireflies
    &[2006, 2007],                                     // Snails
    &[4334, 4335, 4336, 4337, 4338, 4339],             // Dragonflies
    &[4464, 4465],                                     // Turtles
    &[5212, 5300],                                     // Macaws
    &[5312, 5313],                                     // Cockatiels
    &[399, 1250],                                      // Cloud Balloons
    &[1163, 1251],                                     // Blizzard Balloons
    &[983, 1252],                                      // Sandstorm Balloons
    &[4767, 5453],                                     // Critter Guides
    &[5309, 5454],                                     // Nature Guides
    &[2625, 2626],                                     // Seashells
    &[
        4009, 4282, 4283, 4284, 4285, 4286, 4287, 4288, 4289, 4290, 4291, 4292, 4293, 4294, 4295,
        4296, 4297, 5277, 5278,
    ], // Fruit
    &[3736, 3737, 3738],                               // Balloons
    &[381, 1184],                                      // Cobalt Bars
    &[382, 1191],                                      // Mythril Bars
    &[391, 1198],                                      // Adamantite Bars
    &[
        4831, 4832, 4833, 4834, 4835, 4836, 4837, 4838, 4839, 4840, 4841, 4842, 4843, 4844,
    ], // Gem Critters
    &[50, 3199],                                       // Magic Mirrors
    &[9, 619, 620, 621, 911, 1729, 2503, 2504, 5215],  // Wood
    &[3, 61, 409, 836],                                // Stone
    &[169, 370, 408, 1246, 3272, 3274, 3275, 3338],    // Sand
    &[22, 704],                                        // Iron Bars
    &[21, 705],                                        // Silver Bars
    &[19, 706],                                        // Gold Bars
    &[3456, 3457, 3458, 3459],                         // Lunar Fragments
    &[529, 541, 542, 543, 852, 853, 1151, 4261],       // Pressure Plates
    &[2436, 2437, 2438],                               // Jellyfish
];

impl Containers {
    /// Stage the requests in wire order and commit only if every material is available.
    pub(crate) fn craft(
        &mut self,
        sources: &[i16],
        ingredients: &[CraftIngredient],
        revision: u64,
    ) -> Option<BTreeMap<(i16, u8), ChestStack>> {
        let mut changes = BTreeMap::<_, ChestStack>::new();
        for &CraftIngredient {
            item_or_group,
            amount,
        } in ingredients
        {
            if item_or_group <= 0 || amount <= 0 {
                return None;
            }
            let mut left = amount;
            let group = if item_or_group >= GROUP_OFFSET {
                Some(*RECIPE_GROUPS.get((item_or_group - GROUP_OFFSET) as usize)?)
            } else {
                None
            };
            'sources: for &id in sources {
                for stored in &self.entries.get(&id)?.items {
                    if !group.map_or(stored.item_type == item_or_group, |group| {
                        group.contains(&stored.item_type)
                    }) {
                        continue;
                    }
                    let slot = u8::try_from(stored.slot).ok()?;
                    let item = i16::try_from(stored.item_type).ok()?;
                    let stack = changes.entry((id, slot)).or_insert(ChestStack {
                        stack: stored.stack,
                        prefix: stored.prefix,
                        item,
                    });
                    let amount = left.min(i32::from(stack.stack));
                    stack.stack -= amount as i16;
                    if stack.stack == 0 {
                        stack.item = 0;
                        stack.prefix = 0;
                    }
                    left -= amount;
                    if left == 0 {
                        break 'sources;
                    }
                }
            }
            if left != 0 {
                return None;
            }
        }
        for (&(id, slot), &stack) in &changes {
            self.edit_slot(id, slot, stack, revision);
        }
        Some(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_ingredients_cannot_spend_the_same_stack_twice() {
        let mut containers = Containers::default();
        let chest = containers.create([10, 10], 1).unwrap();
        let contents = ChestStack {
            item: 9,
            stack: 5,
            prefix: 0,
        };
        assert!(containers.edit_slot(chest, 0, contents, 1));
        let ingredients = [
            CraftIngredient {
                item_or_group: 9,
                amount: 3,
            },
            CraftIngredient {
                item_or_group: GROUP_OFFSET + 25,
                amount: 3,
            },
        ];
        assert!(containers.craft(&[chest], &ingredients, 2).is_none());
        assert!(containers.changes(1).is_empty());
        assert_eq!(containers.entries[&chest].items[0].stack, 5);
    }
}
