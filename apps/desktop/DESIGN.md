# Skills settings

The primary task is to inspect available skills and maintain user or trusted-project `SKILL.md` files. `AgentStore` owns snapshots and mutations; the page owns search, selected scope, editor drafts and pending UI. The page uses the existing settings layout, `Segmented`, icon, button, input and switch patterns. All controls keep keyboard focus and accessible names; scrolling belongs to the page, with long Markdown kept inside the editor.

## Motion inventory

| Change | Tool and tokens | Reduced motion |
| --- | --- | --- |
| Button, menu and tab hover/press | Existing accent wash and active state, short color transition; no layout movement | Instant via `motion-reduce:transition-none` |
| User/project and workspace selection | Existing `Segmented` selection indicator; project changes query the selected existing workspace | Existing component reduced-motion behavior |
| Skill enable switch | Existing track color and thumb transform transitions | Instant via `motion-reduce:transition-none` |
| Refresh in progress | Refresh glyph spins only while a request is pending | Static glyph via `motion-reduce:animate-none` |
| Search, filtered rows and action results | Immediate content update; no per-keystroke or decorative list animation | Same |
| Editor opens, closes or switches skill | Native `Dialog` fade and focus management | `animation="none"` when reduced motion is requested |
| Delete confirmation | Native `AlertDialog` presentation and focus management | Platform-controlled |
| Project trust confirmation before sending | App-styled `Dialog` fade and focus management; message submission remains blocked and the draft is preserved for the next explicit send | `animation="none"` when reduced motion is requested |
| Loading, empty and error states | Immediate state replacement; refreshing keeps current rows usable | Same |
| Drag, swipe, continuous/live motion and sound | None | Not applicable |
