import os, re, shutil, sys
dst = sys.argv[1]
want = ["intel/iwlwifi", "rtw88", "rtw89", "rtlwifi", "ath9k_htc", "ath10k", "brcm", "cypress"]
files = [os.path.join(r, f) for d in want for r, _, fs in os.walk(d) for f in fs]
files += [os.path.join(r, f) for r, _, fs in os.walk("mediatek") for f in fs
          if re.match(r"(WIFI_|mt7)", f) or "/mt79" in r]
# Intel: solo la versión más reciente del firmware de cada modelo (310 MB → ~50 MB)
best = {}
for f in files:
    m = re.match(r"(.*/iwlwifi-.*)-(\d+)\.ucode$", f)
    if m and int(m.group(2)) > best.get(m.group(1), (0, ""))[0]: best[m.group(1)] = (int(m.group(2)), f)
newest = {v[1] for v in best.values()}
files = [f for f in files if not re.search(r"iwlwifi-.*-\d+\.ucode$", f) or f in newest]
for f in files:
    if os.path.islink(f): continue
    os.makedirs(os.path.join(dst, os.path.dirname(f)), exist_ok=True)
    shutil.copy2(f, os.path.join(dst, f))
# enlaces de WHENCE (p. ej. iwlwifi-X.ucode -> intel/iwlwifi/iwlwifi-X.ucode) cuyo destino se instaló
n = 0
for l in open("WHENCE", errors="replace"):
    m = re.match(r"Link: (\S+) -> (\S+)", l)
    if not m: continue
    link, target = m.groups()
    if os.path.exists(os.path.join(dst, os.path.dirname(link), target)) and not os.path.lexists(os.path.join(dst, link)):
        os.makedirs(os.path.join(dst, os.path.dirname(link)), exist_ok=True)
        os.symlink(target, os.path.join(dst, link)); n += 1
print(len(files), "archivos de firmware,", n, "enlaces")
