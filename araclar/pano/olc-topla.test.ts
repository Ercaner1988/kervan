import { expect, test } from 'bun:test';
import { veri } from './olc-topla';
import kaynak from './varsayim.json';
import kayit from '../../port/pano/veri.json';

test('Kayıt defteri ve entegrasyon testleri ayrı sayılır', () => {
  const o = veri.olcum as typeof kayit.olcum;
  expect(o.saglayici.yerlesik.slice().sort()).toEqual(['claude','copilot','copilot-m365','deepseek','gemini','kimi','perplexity','qwen','z.ai']);
  expect(o.test.entegrasyon).toBeGreaterThan(0);
  expect(o.test.birim).toBeGreaterThan(0);
  expect(o.test).toEqual(kayit.olcum.test);
  expect(o.saglayici).toEqual(kayit.olcum.saglayici);
  expect(o).not.toHaveProperty('canli_yapilandirma');
});

test('İki payda kaynakla uyumlu; v1 yalnız arka ucu dışlar', () => {
  expect(kayit.degerlendirme).toEqual(veri.degerlendirme);
  for (const p of veri.degerlendirme.paydalar) {
    const v1 = p.id === 'v1';
    expect(p.agirlik).toBe(v1 ? 101 : 110);
    expect(p.satirlar.filter(s => s.disarida).map(s => s.id)).toEqual(v1 ? ['arka-uc'] : []);
    const alanlar = kaynak.alanlar.filter(a => !v1 || a.id !== 'arka-uc');
    for (const alan of alanlar) {
      expect(alan.kanit.length).toBeGreaterThan(0);
      const a = p.yeniden[alan.id] ?? alan;
      expect(a.gerekce.trim().length).toBeGreaterThan(0);
      expect(0 <= a.alt && a.alt <= a.yuzde && a.yuzde <= a.ust && a.ust <= 100).toBe(true);
    }
    for (const k of ['alt','yuzde','ust'] as const) {
      const toplam = alanlar.reduce((n,a) => n + a.agirlik * (v1 && a.id === 'saglayici' ? kaynak.paydalar[1].yeniden.saglayici![k] : a[k]), 0);
      expect(p[k]).toBeCloseTo(toplam / p.agirlik, 8);
    }
  }
});
