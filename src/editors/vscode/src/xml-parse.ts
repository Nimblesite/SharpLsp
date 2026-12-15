import { XMLParser } from 'fast-xml-parser';

type ParserOptions = NonNullable<ConstructorParameters<typeof XMLParser>[0]>;

/** The five entities XML itself predefines. */
const XML_ENTITIES: ReadonlyMap<string, string> = new Map([
  ['lt', '<'],
  ['gt', '>'],
  ['amp', '&'],
  ['quot', '"'],
  ['apos', "'"],
]);

/** One `&#N;`, `&#xH;` or `&name;` reference. */
const REFERENCE = /&(?:#(\d+)|#x([0-9a-fA-F]+)|(\w+));/g;

/** The character a numeric reference names; the reference itself when it names none. */
function character(codePoint: number, reference: string): string {
  const validScalar =
    codePoint > 0 && codePoint <= 0x10ffff && (codePoint < 0xd800 || codePoint > 0xdfff);
  return validScalar ? String.fromCodePoint(codePoint) : reference;
}

/** `text` with every reference decoded exactly once: `&amp;#xD;` is the text `&#xD;`. */
function decodeReferences(text: string): string {
  return text.replace(
    REFERENCE,
    (reference: string, decimal?: string, hex?: string, name?: string) => {
      if (decimal !== undefined) return character(Number.parseInt(decimal, 10), reference);
      if (hex !== undefined) return character(Number.parseInt(hex, 16), reference);
      return XML_ENTITIES.get(name ?? '') ?? reference;
    },
  );
}

/**
 * Decodes XML's own references - the five predefined entities and decimal or
 * hex character references - and nothing else. The parser's built-in decoder
 * leaves character references alone unless its deprecated `htmlEntities` flag
 * is set (#695). Entities a document declares in a DOCTYPE stay as written:
 * no report SharpLsp reads declares any, and never expanding them rules out
 * entity-expansion attacks.
 */
export const xmlReferenceDecoder: NonNullable<ParserOptions['entityDecoder']> = {
  decode: decodeReferences,
  reset: () => undefined,
  setXmlVersion: () => undefined,
  setExternalEntities: () => undefined,
  addInputEntities: () => undefined,
};

/**
 * Typed XML parser over `fast-xml-parser`. `XMLParser.parse()` is declared as
 * returning `any` in its `.d.ts` and `consistent-type-assertions` forbids `as`;
 * centralizing this boundary keeps every caller free of `eslint-disable`.
 */
export class TypedXmlParser<T> {
  private readonly parser: XMLParser;

  constructor(options?: ParserOptions) {
    this.parser = new XMLParser(options);
  }

  public parse(xml: string): T {
    // eslint-disable-next-line @typescript-eslint/no-unsafe-return -- fast-xml-parser types parse() as any and consistent-type-assertions forbids `as`
    return this.parser.parse(xml);
  }
}
