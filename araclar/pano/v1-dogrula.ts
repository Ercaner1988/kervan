import path from "node:path";

const kok = path.resolve(import.meta.dir, "../..");

export const asamalar = [
  { ad: "Pano TypeScript tür denetimi", komut: ["bun", "run", "--cwd", "araclar/pano", "typecheck"] },
  { ad: "Rust çalışma alanı", komut: ["cargo", "test", "--workspace", "--locked", "--offline", "--no-fail-fast"] },
  { ad: "Safe Rust ve Windows FFI istisnaları", komut: ["cargo", "clippy", "--workspace", "--locked", "--offline", "--all-targets", "--no-deps", "--", "-D", "unsafe_code", "-D", "clippy::undocumented_unsafe_blocks", "-D", "warnings"] },
  { ad: "Windows FFI paketi dışındaki kesin unsafe yasağı", komut: ["cargo", "clippy", "--workspace", "--exclude", "kervan-surec", "--locked", "--offline", "--all-targets", "--no-deps", "--", "-F", "unsafe_code", "-D", "warnings"] },
  { ad: "Pano ve eklentiler", komut: ["bun", "test", "araclar/pano", "eklenti/test", "eklenti-openchamber/servis.test.js"] },
];

export function dogrula(kos: (komut: string[]) => boolean) {
  for (const { ad, komut } of asamalar) {
    console.log(`\n[v1] ${ad}`);
    if (!kos(komut)) return { ok: false, asama: ad } as const;
  }
  return { ok: true } as const;
}

if (import.meta.main) {
  try {
    const sonuc = dogrula((komut) => {
      const calisan = Bun.spawnSync(komut, {
        cwd: kok,
        stdin: "ignore",
        stdout: "inherit",
        stderr: "inherit",
        timeout: 180_000,
      });
      if (calisan.exitedDueToTimeout) console.error("[v1] Aşama süre sınırına ulaştı (180 sn).");
      return calisan.success && !calisan.exitedDueToTimeout;
    });
    if (sonuc.ok) console.log("\n[v1] Yerel doğrulama geçti.");
    else {
      console.error(`\n[v1] Doğrulama durdu: ${sonuc.asama}`);
      process.exitCode = 1;
    }
  } catch (hata) {
    console.error("[v1] Doğrulama çalıştırılamadı:", hata);
    process.exitCode = 1;
  }
}
