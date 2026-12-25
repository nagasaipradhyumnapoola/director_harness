import { isValidElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createElement } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { match, t, tx, use } from "./language";

afterEach(() => use({}));

describe("languages", () => {
  it("takes the first one that somebody reads and the app has", () => {
    expect(match(["es-MX", "en"])).toBe("es");
    expect(match(["it-IT", "es"])).toBe("es");
    expect(match(["it"])).toBe("en");
    expect(match([])).toBe("en");
    expect(match(["pt-BR", "pt"], ["en", "pt", "pt-BR"])).toBe("pt-BR");
  });
  it("goes by what somebody reads where the country is another", () => {
    expect(["zh", "zh-CN", "zh-SG", "zh-Hans-HK"].map((w) => match([w]))).toEqual(Array(4).fill("zh-Hans"));
    expect(["zh-TW", "zh-HK", "zh-Hant", "zh-Hant-CN"].map((w) => match([w]))).toEqual(Array(4).fill("zh-Hant"));
    expect(["pt", "pt-PT", "de-AT", "ja-JP"].map((w) => match([w]))).toEqual(["pt-BR", "pt-BR", "de", "ja"]);
    // Serbian is written in both; neither is Russian.
    expect(match(["sr-Cyrl"])).toBe("en");
    expect(match(["not a language", "ko"])).toBe("ko");
  });
  it("puts the parts where the language wants them", () => {
    use({ "{0} of {1}": "de {1}, {0}", "Open|state": "Abierto" });
    expect(t("{0} of {1}", [2, 5])).toBe("de 5, 2");
    expect(t("Open|state")).toBe("Abierto");
  });
  it("says it in English where there is no translation", () => {
    expect(t("Open|state")).toBe("Open");
    expect(t("Go to {0}", ["shop"])).toBe("Go to shop");
  });
  it("leaves what is put in as it is", () => {
    // A name with braces is not looked up again.
    expect(t("{0} and {1}", ["{1}", "b"])).toBe("{1} and b");
  });
  it("puts elements between words", () => {
    use({ "Go to {0} now.": "Ahora, a {0}." });
    const e = tx("Go to {0} now.", [createElement("b", null, "shop")]);
    expect(isValidElement(e)).toBe(true);
    expect(renderToStaticMarkup(e as never)).toBe("Ahora, a <b>shop</b>.");
  });
});
