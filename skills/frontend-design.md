# Frontend design quality

> Read before building or changing any user interface. Stay inside the product's own design, cover every state, size and theme, keep it usable for everyone, and check the result with screenshots.

## Stay inside the product
- Use the components, spacing steps, corner sizes, fonts, icons and theme colours that are already there. A colour with a theme name is never typed as a value, and no new UI library comes in.
- With a reference image from the owner, work until yours matches: order, sizes, gaps, alignment. Put both side by side before you say it is done.
- For a new product without a design, agree on three things first: one accent colour, one or two fonts and a spacing scale. Then use only those.

## Every screen works
- Phone first: nothing scrolls sideways at 360 px, buttons are at least 40 px high, text fields use 16 px or larger so iOS does not zoom, and installed apps respect the safe areas.
- Light and dark both. Body text has at least 4.5:1 contrast.
- All states exist: loading, nothing yet, failed, very long text, very many items, slow network. An error says what happened and what to do next.
- It works without a mouse: focus is visible, Tab goes in reading order, Escape closes what is open.
- Pictures keep their shape, load when needed and have alt text.
- Movement explains a change and stops for people who asked for less motion.

## Words
Plain, short, from the user's side. A button says what it does ("Save changes"), and the same thing has the same name everywhere.

## Leave out
Decoration that says nothing: every block in the same soft-shadow card, colour washes, small capital labels above each heading, numbers on things that have no order, one coloured word in a headline, an arrow on every button. Keep such things only where the product already has them.

## CSS
- Change the rule that is there before you add another one later in the file. Keep selectors short.
- No `!important`, unless the code already does it for that case.
- Take out styles that nothing uses after your change.

## Check
Take the screenshots of the ui-testing skill, open them with `view_image`, and fix what looks off before you report.
