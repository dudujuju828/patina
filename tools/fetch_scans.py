"""Download CC0 scanned PBR materials (ambientCG and Poly Haven, 1K) for measuring real ranges.

    python tools/fetch_scans.py --out <folder>  [--only ambientcg|polyhaven] [--workers 4]

Keeps, per material, only the maps the measurement needs (colour, roughness, metalness) plus the
library's own tags, in <folder>/<library>/<id>/. Safe to re-run: finished materials are skipped.
Both libraries are CC0 (https://ambientcg.com/license, https://polyhaven.com/license).
About 7 GB from ambientCG (2,000+ materials as 1K PNG zips) and 1 GB from Poly Haven (875 textures,
1K JPG), most of it downloaded and discarded: only a third of each zip is kept.
"""
import argparse, concurrent.futures as cf, io, json, os, sys, time, urllib.request, zipfile

UA = {"User-Agent": "patina-measure/0.1 (texture statistics)"}


def get(url, tries=4):
    for k in range(tries):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=120) as r:
                return r.read()
        except Exception as e:  # network hiccup: back off and retry
            if k == tries - 1:
                raise
            time.sleep(2 + 4 * k)


def ambientcg(out, workers):
    assets, offset = [], 0
    while True:
        d = json.loads(get(f"https://ambientcg.com/api/v2/full_json?type=Material&limit=250&offset={offset}&include=downloadData,tagData"))
        assets += d["foundAssets"]
        offset += 250
        if offset >= d["numberOfResults"]:
            break
    print(f"ambientCG: {len(assets)} materials", flush=True)

    def one(a):
        dest = os.path.join(out, "ambientcg", a["assetId"])
        if os.path.exists(os.path.join(dest, "meta.json")):
            return 0
        cats = a.get("downloadFolders", {}).get("default", {}).get("downloadFiletypeCategories", {})
        zips = cats.get("zip", {}) if isinstance(cats, dict) else {}
        dl = [x for x in (zips.get("downloads", []) if isinstance(zips, dict) else []) if x.get("attribute") == "1K-PNG"]
        if not dl:
            return 0
        z = zipfile.ZipFile(io.BytesIO(get(dl[0]["downloadLink"])))
        os.makedirs(dest, exist_ok=True)
        kept = []
        for n in z.namelist():
            base = os.path.basename(n)  # never trust paths inside the archive
            if base.lower().endswith(".png") and any(k in base for k in ("_Color", "_Roughness", "_Metalness")):
                with open(os.path.join(dest, base), "wb") as f:
                    f.write(z.read(n))
                kept.append(base)
        meta = {"library": "ambientcg", "id": a["assetId"], "tags": a.get("tags", []), "category": a.get("displayCategory", ""), "files": kept, "licence": "CC0"}
        with open(os.path.join(dest, "meta.json"), "w") as f:
            json.dump(meta, f)
        return dl[0]["size"]

    run(assets, one, workers, "ambientCG")


def polyhaven(out, workers):
    assets = json.loads(get("https://api.polyhaven.com/assets?type=textures"))
    print(f"Poly Haven: {len(assets)} textures", flush=True)

    def one(item):
        pid, info = item
        dest = os.path.join(out, "polyhaven", pid)
        if os.path.exists(os.path.join(dest, "meta.json")):
            return 0
        files = json.loads(get(f"https://api.polyhaven.com/files/{pid}"))
        os.makedirs(dest, exist_ok=True)
        kept, size = [], 0
        for key, name in (("Diffuse", "Color"), ("Rough", "Roughness"), ("Metal", "Metalness")):
            f = files.get(key, {}).get("1k", {}).get("jpg")
            if f:
                data = get(f["url"])
                with open(os.path.join(dest, f"{pid}_{name}.jpg"), "wb") as fh:
                    fh.write(data)
                kept.append(f"{pid}_{name}.jpg")
                size += len(data)
        meta = {"library": "polyhaven", "id": pid, "tags": info.get("tags", []), "category": info.get("categories", []), "files": kept, "licence": "CC0"}
        with open(os.path.join(dest, "meta.json"), "w") as f:
            json.dump(meta, f)
        return size

    run(list(assets.items()), one, workers, "Poly Haven")


def run(items, fn, workers, name):
    done, total, t0 = 0, 0, time.time()
    with cf.ThreadPoolExecutor(workers) as ex:
        for fut in cf.as_completed([ex.submit(fn, a) for a in items]):
            done += 1
            try:
                total += fut.result()
            except Exception as e:
                print(f"  {name}: failed one: {e}", flush=True)
            if done % 100 == 0:
                print(f"  {name}: {done}/{len(items)}, {total / 1e9:.2f} GB, {time.time() - t0:.0f}s", flush=True)
    print(f"{name}: done, {total / 1e9:.2f} GB downloaded", flush=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True)
    ap.add_argument("--only", choices=["ambientcg", "polyhaven"])
    ap.add_argument("--workers", type=int, default=4)
    a = ap.parse_args()
    if a.only != "ambientcg":
        polyhaven(a.out, a.workers)
    if a.only != "polyhaven":
        ambientcg(a.out, a.workers)
