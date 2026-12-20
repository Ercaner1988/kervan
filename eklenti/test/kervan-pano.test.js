import { expect, test } from 'bun:test';
import { parseHTML } from 'linkedom';

const pano = new URL('../../port/pano/', import.meta.url);

test('Pano: kapsam değişince alan sayısı, ağırlığı ve sağlayıcı puanı birlikte değişir', async () => {
  const { document } = parseHTML(await Bun.file(new URL('index.html', pano)).text());
  const kod = await Bun.file(new URL('pano.js', pano)).text();
  const veri = await Bun.file(new URL('veri.json', pano)).json();
  const secici = document.querySelector('#kapsam');
  let secim = secici.querySelector('option').value;
  Object.defineProperty(secici, 'value', { get: () => secim });
  new Function('document', 'localStorage', 'fetch', kod)(
    document, { getItem: () => null }, async () => Response.json(veri),
  );
  await Bun.sleep(0);
  for (const [id, sayi, agirlik] of [['v1', 15, 101], ['omni', 16, 110]]) {
    if (id !== secim) {
      secim = id;
      secici.onchange();
    }
    expect(document.querySelector('#d-alan').textContent).toBe(`${sayi} alan`);
    expect(document.querySelector('#d-agirlik').textContent).toBe(String(agirlik));
    const alan = veri.degerlendirme.alanlar.find((a) => a.id === 'saglayici');
    const kart = [...document.querySelectorAll('#alanlar article')]
      .find((e) => e.querySelector('.alan-ad').textContent === alan.ad);
    const puan = veri.degerlendirme.paydalar.find((p) => p.id === id)
      .satirlar.find((a) => a.id === alan.id).yuzde;
    expect(kart.querySelector('.yuzde').textContent).toBe(`%${puan.toFixed(1).replace('.', ',')}`);
    expect(document.querySelectorAll('#alanlar article')).toHaveLength(sayi);
  }
});
