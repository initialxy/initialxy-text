use initialxy_text::commands::{Action, PaletteItem, PaletteTarget, COMMANDS};
use std::collections::HashSet;

#[test]
fn commands_are_unique_and_palette_items_use_the_registry() {
    let actions: HashSet<_> = COMMANDS.iter().map(|command| command.action).collect();
    assert_eq!(actions.len(), COMMANDS.len());
    for command in COMMANDS {
        assert_eq!(command.action.definition(), Some(command));
        assert!(!command.name.is_empty());
    }
    let item = PaletteItem::action(Action::Find);
    assert_eq!(item.target, PaletteTarget::Action(Action::Find));
    assert_eq!(item.label, "Find: Find");
    assert_eq!(item.hint, "Ctrl+F");

    let copy = Action::CopyPath.definition().unwrap();
    assert_eq!(copy.name, "File: Copy Path");
    assert_eq!(copy.shortcut, "Ctrl+Alt+C");
    let copy_relative = Action::CopyRelativePath.definition().unwrap();
    assert_eq!(copy_relative.name, "File: Copy Relative Path");
    assert_eq!(copy_relative.shortcut, "Ctrl+Shift+Alt+C");

    for (action, name) in [
        (Action::IndentWithTabs, "Edit: Indent with Tabs"),
        (Action::IndentWithSpaces, "Edit: Indent with Spaces"),
        (Action::SetTabSize2, "Edit: Set Tab Size to 2"),
        (Action::SetTabSize4, "Edit: Set Tab Size to 4"),
    ] {
        let command = action.definition().unwrap();
        assert_eq!(command.name, name);
        assert_eq!(command.shortcut, "");
    }
}
