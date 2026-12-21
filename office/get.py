import json,subprocess,os
A="photocraft artcraft pdfcraft filmcraft wordcraft lightcraft vectorcraft effectcraft cadcraft gridcraft craft-launcher figcraft designcraft deckcraft soundcraft texturecraft anicraft materialcraft loopcraft stencilcraft fontcraft".split()
out=[]
for r in A:
    d=json.loads(subprocess.run(["curl","-s","-A","curl",f"https://api.github.com/repos/storytold/{r}/releases/latest"],capture_output=True,text=True).stdout)
    if 'assets' not in d: print(r,"SIN VERSIÓN ESTABLE",d.get('message')); continue
    a={x['name']:x for x in d['assets']}
    t=[n for n in a if 'linux-x86_64' in n and n.endswith('.tar.gz')]
    print(r,d['tag_name'],d['published_at'][:10],[(n,a[n]['size']>>20,n+'.asc' in a) for n in t] or ('OTROS',[n for n in a if 'linux' in n.lower() or n.endswith(('.deb','.AppImage'))]))
    for n in t: out.append((r,d['tag_name'],n,a[n]['browser_download_url'],a[n]['digest'].split(':')[1],n+'.asc' in a))
    if 'release-signing-key.asc' in a: print('   clave',a['release-signing-key.asc']['digest'][:20])
json.dump(out,open("rel.json","w"),indent=1)
