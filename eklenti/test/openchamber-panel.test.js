import { expect, test } from 'bun:test';
import { parseHTML } from 'linkedom';

const panel = new URL('../../eklenti-openchamber/panel/', import.meta.url);

test('OpenChamber paneli: İstek ölçümleri, sıfır, bekleme ve eski sürüm', async () => {
  const { document, Event } = parseHTML(await Bun.file(new URL('index.html', panel)).text());
  const kod = await Bun.file(new URL('main.js', panel)).text();
  const dinleyiciler = new Map();
  const durum = {
    kervan: true,
    ozet: { strateji: 'auto', toplam_istek: 0, basarili_istek: 0, ortalama_gecikme_ms: null },
    accounts: { accounts: [
      { index: 0, name: 'Işık', bekliyor: true, son_saatte: 2, saatlik_tavan: 0 },
      { index: 1, name: 'Şule', duraklatildi: 'elle' },
      { index: 2, name: 'İpek' },
    ] },
  };
  const pencere = {
    addEventListener: (ad, islev) => dinleyiciler.set(ad, islev),
    parent: {
      postMessage({ channel, v, type, id, payload }) {
        if (type !== 'service-request') return;
        const veri = payload.path === '/durum' ? durum : {};
        queueMicrotask(() => dinleyiciler.get('message')({
          source: pencere.parent,
          data: { channel, v, type: 'result', id, ok: true, payload: { status: 200, body: JSON.stringify(veri) } },
        }));
      },
    },
  };
  const kart = (ad) => [...document.querySelectorAll('#olcumler .olcu')]
    .find((k) => k.querySelector('span').textContent === ad).querySelector('b').textContent;
  new Function('window', 'document', 'setInterval', kod)(pencere, document, () => 0);
  await Bun.sleep(0);
  expect(document.querySelector('#hataKutusu').textContent).toBe('');
  expect(kart('toplam istek')).toBe('0');
  expect(kart('ortalama gecikme (ms)')).toBe('—');
  expect(document.querySelector('#durumYazi').textContent).toBe('açık · auto');
  expect([...document.querySelectorAll('#hesaplar .rozet')].map((r) => r.textContent))
    .toEqual(['bekliyor', 'duraklatıldı', 'etkin']);
  expect(document.querySelector('#hesaplar').textContent).toContain('Son saat: 2 · Tavan: sınırsız');
  durum.ozet = null;
  document.querySelector('#yenile').dispatchEvent(new Event('click'));
  await Bun.sleep(0);
  expect(kart('toplam istek')).toBe('—');
  expect(document.querySelector('#durumYazi').textContent).toBe('açık · —');
});
