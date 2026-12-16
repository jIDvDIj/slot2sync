import { en } from "../../src/i18n/locales/en";
import { pt } from "../../src/i18n/locales/pt";

const LONG_WORD = "Pneumoultramicroscopicossilico";
const FILLER = "lorem ipsum dolor sit amet consectetur adipiscing elit ";

type Tree = { [key: string]: string | Tree };

/** Stands in for any future language: 40% longer than the longest one, plus an unbreakable word. */
function stretch(english: Tree, portuguese: Tree): Tree {
  return Object.fromEntries(
    Object.entries(english).map(([key, value]) => {
      const other = portuguese[key];
      if (typeof value !== "string") return [key, stretch(value, other as Tree)];
      const target = Math.ceil(Math.max(value.length, String(other).length) * 1.4);
      const padding = FILLER.repeat(10).slice(0, Math.max(0, target - value.length));
      return [key, `${value} ${padding.trim()} ${LONG_WORD}`];
    }),
  );
}

export const pseudo = stretch(en as unknown as Tree, pt as unknown as Tree);
