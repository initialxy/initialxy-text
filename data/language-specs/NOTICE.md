# Bundled language specs: TypeScript

The `typescript*.lang` files in this directory are **not** written by
this project. They are the TypeScript language-spec suite from
GtkSourceView 4.8.4, taken verbatim (byte-identical) from the GNOME
upstream repository:

- Source: https://gitlab.gnome.org/GNOME/gtksourceview/-/tree/4.8.4/data/language-specs
- Author: Jeffery To <jeffery.to@gmail.com>
- License: GNU Lesser General Public License v2.1 or later (LGPL-2.1+)

GtkSourceView 5 dropped this suite; the `libgedit-gtksourceview`
language-spec set shipped on Arch has no `typescript.lang`. `text`
embeds these files and registers them with its
`GtkSourceLanguageManager` search path at startup so `.ts` files get
real TypeScript highlighting instead of falling back to JavaScript.

The suite is 10 inter-referencing files (`typescript.lang` plus the
`typescript-js-*` and `typescript-type-*` helpers and `typescript-jsx`);
all of them must ship together. License headers are preserved
unchanged. See `https://www.gnu.org/licenses/` for the LGPL text.
