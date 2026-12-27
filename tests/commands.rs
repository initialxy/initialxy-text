use initialxy_text::commands::{Action, COMMANDS};
use initialxy_text::commands::{PaletteItem, PaletteTarget};
use std::collections::HashSet;

#[test]
fn command_actions_are_unique_and_have_metadata() {
    let actions: HashSet<_> = COMMANDS.iter().map(|command| command.action).collect();
    assert_eq!(actions.len(), COMMANDS.len());
    for command in COMMANDS {
        assert_eq!(command.action.definition(), Some(command));
        assert!(!command.name.is_empty());
    }
}

#[test]
fn palette_action_items_use_the_registry() {
    let item = PaletteItem::action(Action::Find);
    assert_eq!(item.target, PaletteTarget::Action(Action::Find));
    assert_eq!(item.label, "Find: Find");
    assert_eq!(item.hint, "Ctrl+F");
}
