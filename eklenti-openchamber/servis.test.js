import { expect, test } from "bun:test";

test("Işık: panel yetkisi, ölçüm, eski sürüm ve yönlendirme", async () => {
  let saglik = 503;
  let kod = 200;
  const ozet = { toplam_istek: 8, basarili_istek: 7, ortalama_gecikme_ms: 125 };
  const ag = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    async fetch(req) {
      const yol = new URL(req.url).pathname;
      if (yol === "/health") return Response.json({}, { status: saglik });
      if (yol === "/kervan/durum") return Response.json(ozet, { status: kod });
      if (yol === "/yonlendirme" && req.method === "POST") {
        const veri = await req.json();
        return Response.json(veri, { status: veri.strateji === "auto" ? 200 : 400 });
      }
      return Response.json({});
    },
  });
  let servis;
  try {
    const gecici = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() });
    const adres = gecici.url.origin;
    const port = String(gecici.port);
    await gecici.stop(true);
    const token = crypto.randomUUID();
    servis = Bun.spawn([process.execPath, "service/main.js"], {
      cwd: import.meta.dir, timeout: 8000,
      env: { ...process.env, OPENCHAMBER_SERVICE_PORT: port, OPENCHAMBER_SERVICE_TOKEN: token, KERVAN_URL: ag.url.origin },
    });
    const sor = (strateji) => fetch(adres + (strateji ? "/yonlendirme" : "/durum"), {
      headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
      method: strateji ? "POST" : "GET", body: strateji ? JSON.stringify({ strateji }) : undefined,
      signal: AbortSignal.timeout(2000),
    });
    for (let i = 0; i < 60; i++) {
      if (await fetch(adres + "/health").catch(() => null)) break;
      await Bun.sleep(25);
    }
    expect((await fetch(adres + "/durum")).status).toBe(401);
    expect((await (await sor()).json()).kervan).toBe(false);
    saglik = 200;
    expect(await (await sor()).json()).toMatchObject({ kervan: true, ozet });
    kod = 404;
    expect((await (await sor()).json()).ozet).toBeNull();
    expect(await (await sor("auto")).json()).toEqual({ strateji: "auto" });
    expect((await sor("Şule")).status).toBe(400);
  } finally {
    servis?.kill();
    await servis?.exited;
    await ag.stop(true);
  }
}, 10000);
