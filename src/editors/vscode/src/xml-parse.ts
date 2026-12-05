import { XMLParser } from 'fast-xml-parser';

/**
 * Typed XML parser over `fast-xml-parser`. `XMLParser.parse()` is declared as
 * returning `any` in its `.d.ts` and `consistent-type-assertions` forbids `as`;
 * centralizing this boundary keeps every caller free of `eslint-disable`.
 */
export class TypedXmlParser<T> {
  private readonly parser: XMLParser;

  constructor(options?: ConstructorParameters<typeof XMLParser>[0]) {
    this.parser = new XMLParser(options);
  }

  public parse(xml: string): T {
    // eslint-disable-next-line @typescript-eslint/no-unsafe-return -- fast-xml-parser types parse() as any and consistent-type-assertions forbids `as`
    return this.parser.parse(xml);
  }
}
