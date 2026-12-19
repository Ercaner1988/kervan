import { expect, test } from "bun:test";
import { asamalar, dogrula } from "./v1-dogrula";

test("İkinci doğrulama başarısızsa kalan kapı çalıştırılmaz", () => {
  const calisanlar: string[][] = [];
  const sonuc = dogrula((komut) => {
    calisanlar.push(komut);
    return calisanlar.length < 2;
  });
  expect(sonuc).toEqual({ ok: false, asama: asamalar[1].ad });
  expect(calisanlar).toEqual(asamalar.slice(0, 2).map(({ komut }) => komut));
});

test("Bütün v1 doğrulamaları geçmeli", () => {
  const calisanlar: string[][] = [];
  const sonuc = dogrula((komut) => {
    calisanlar.push(komut);
    return true;
  });
  expect(sonuc).toEqual({ ok: true });
  expect(calisanlar).toEqual(asamalar.map(({ komut }) => komut));
});
