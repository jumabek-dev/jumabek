# -*- coding: utf-8 -*-
# Regenerates banner.svg, skill-tree.svg and session.svg next to this file:
#   python assets/readme/gen_readme.py
import math
import os

OUT = os.path.dirname(os.path.abspath(__file__))
PAPER="#efe7d2"; PAPER2="#f6f0de"; INK="#2b2a26"; VER="#b0302a"; MUT="#5a5648"
SERIF="Georgia, 'Times New Roman', serif"; MONO="ui-monospace, SFMono-Regular, Menlo, Consolas, 'Liberation Mono', monospace"; SANS="-apple-system, 'Segoe UI', Helvetica, Arial, sans-serif"
BR=[("SKILLS","#1f6f6b",["Any language","JSON lines","Drop-in dir","Own process","rss_parser"]),
("SELF-BUILD",INK,["Ask first","Write","Build","Preflight","Install"]),
("MIND","#a8661a",["Memory","Pinned facts","Vector (opt)","Topics","Cost meter"]),
("TEAM","#7a3b69",["Roles","Rights narrow","Task board","Live control","2 levels"]),
("ALWAYS ON","#2f5fa3",["Reminders","Cron","Folder watch","Inbox","Voice (half)"]),
("GUARD",VER,["Work modes","Snapshots","Perms narrow","Dies w/ parent","Not a jail"])]
ANG=[160,132,104,76,48,20]; RAD=[205,280,355,430,505]
def float_g(inner,dur,dx,dy):
    return '<g><animateTransform attributeName="transform" type="translate" values="0 0;%s %s;%s %s;0 0" dur="%ss" repeatCount="indefinite" calcMode="spline" keyTimes="0;0.4;0.75;1" keySplines="0.45 0 0.55 1;0.45 0 0.55 1;0.45 0 0.55 1"/>%s</g>'%(dx,dy,-dx,-dy/2,dur,inner)
def tree(cx,cy,rad,w,h,fs,labels=True,tags=True,nmax=5):
    out=[]; nodes=[]
    for bi,(tag,col,names) in enumerate(BR):
        px,py=cx,cy
        for ni,nm in enumerate(names[:nmax]):
            sg=1 if ANG[bi]>90 else -1
            th=math.radians(ANG[bi]-sg*[7,4,0,0,4,7][bi]*ni)
            r=rad[ni]; x=cx+r*math.cos(th); y=cy-r*math.sin(th)
            dash=nm in("Voice (half)","Not a jail")
            new=nm=="rss_parser"
            c=VER if new else col
            out.append('<line x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f" stroke="%s" stroke-width="3"%s/>'%(px,py,x,y,c,' opacity="0.55"' if dash else ''))
            fill=PAPER
            rect='<rect x="%.1f" y="%.1f" width="%d" height="%d" fill="%s" stroke="%s" stroke-width="3"%s/>'%(x-w/2,y-h/2,w,h,fill,c,' stroke-dasharray="6 4"' if (dash or new) else '')
            txt='<text x="%.1f" y="%.1f" text-anchor="middle" font-family="%s" font-size="%s" font-weight="600" fill="%s">%s</text>'%(x,y+fs*0.35,SANS,fs,INK,nm) if labels else ''
            nodes.append(float_g(rect+txt,4.2+((bi*5+ni*3)%7)*0.45,3+(bi+ni)%3,-5-(bi*ni)%4))
            px,py=x,y
        if tags:
            tx=cx+(rad[-1]+56)*math.cos(th); ty=cy-(rad[-1]+56)*math.sin(th)-(10 if ANG[bi]>=132 or ANG[bi]<=48 else 0)
            nodes.append('<text x="%.1f" y="%.1f" text-anchor="middle" font-family="%s" font-size="13" font-weight="600" letter-spacing="1.5" fill="%s">%s</text>'%(tx,ty+4,MONO,col,tag))
    return ''.join(out)+''.join(nodes)
# ---------- banner
def banner():
    W,H=1280,420
    t=tree(1010,372,[95,150,205,260,315],62,22,10.5,labels=False,tags=False,nmax=4)
    s=('<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 %d %d" width="%d" height="%d" role="img" aria-label="JumaBek: an assistant that writes its own skills when it runs out of them">'%(W,H,W,H)
     +'<rect width="%d" height="%d" fill="%s"/><rect x="8" y="8" width="%d" height="%d" fill="none" stroke="%s" stroke-width="5"/>'%(W,H,PAPER,W-16,H-16,INK)
     +'<g fill="none" stroke="#c4b896" stroke-width="1.5" stroke-dasharray="4 6"><circle cx="1010" cy="372" r="190"/><circle cx="1010" cy="372" r="300"/></g>'
     +t
     +'<circle cx="1010" cy="372" r="34" fill="%s"/><text x="1010" y="378" text-anchor="middle" font-family="%s" font-weight="700" font-size="16" fill="%s">JUMA</text>'%(INK,SERIF,PAPER)
     +'<circle cx="1010" cy="372" r="34" fill="none" stroke="%s" stroke-width="3"><animate attributeName="r" values="34;70" dur="2.6s" repeatCount="indefinite"/><animate attributeName="opacity" values="0.8;0" dur="2.6s" repeatCount="indefinite"/></circle>'%VER
     +'<text x="70" y="96" font-family="%s" font-size="17" letter-spacing="3" fill="%s">AGENT  ·  RUST  ·  AGPL-3.0</text>'%(MONO,VER)
     +'<text x="66" y="215" font-family="%s" font-size="132" font-weight="700" fill="%s">JumaBek</text>'%(SERIF,INK)
     +'<text x="72" y="268" font-family="%s" font-size="26" fill="%s">An assistant that writes its own skills</text>'%(SERIF,INK)
     +'<text x="72" y="304" font-family="%s" font-size="26" fill="%s">when it runs out of them.</text>'%(SERIF,INK)
     +'<text x="72" y="360" font-family="%s" font-size="15" fill="%s">Juma is Friday in Kazakh. The one that came after Jarvis.</text>'%(MONO,MUT)
     +'</svg>')
    open(os.path.join(OUT,'banner.svg'),'w',encoding='utf-8').write(s)
# ---------- tree
def treesvg():
    W,H=1160,700
    s=('<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 %d %d" width="%d" height="%d" role="img" aria-label="The skill tree: six branches of what JumaBek does">'%(W,H,W,H)
     +'<rect width="%d" height="%d" fill="%s"/><rect x="4" y="4" width="%d" height="%d" fill="none" stroke="%s" stroke-width="4"/>'%(W,H,PAPER2,W-8,H-8,INK)
     +'<g fill="none" stroke="#cfc5a8" stroke-width="1.5" stroke-dasharray="4 6"><circle cx="580" cy="650" r="280"/><circle cx="580" cy="650" r="430"/><circle cx="580" cy="650" r="505"/></g>'
     +tree(580,650,RAD,98,36,11.5)
     +'<circle cx="580" cy="650" r="46" fill="%s"/><text x="580" y="656" text-anchor="middle" font-family="%s" font-weight="700" font-size="18" fill="%s">JUMA</text>'%(INK,SERIF,PAPER)
     +'<circle cx="580" cy="650" r="46" fill="none" stroke="%s" stroke-width="3"><animate attributeName="r" values="46;100" dur="2.6s" repeatCount="indefinite"/><animate attributeName="opacity" values="0.8;0" dur="2.6s" repeatCount="indefinite"/></circle>'%VER
     +'<text x="24" y="40" font-family="%s" font-size="13" fill="%s">Dashed nodes are the honest ones.</text>'%(MONO,MUT)
     +'</svg>')
    open(os.path.join(OUT,'skill-tree.svg'),'w',encoding='utf-8').write(s)
# ---------- session (paper-toned terminal with typing)
def session():
    W,H=1000,470; CW=9.0; FS=15; X=34; Y0=112; LH=30
    DUR=22.0
    lines=[ # text, colour, start s, speed chars/s
     ("$ jumabek",INK,0.5),
     ("> summarise the feed at example.org/rss",INK,1.4),
     ("juma: no skill for this. build rss_parser? [y/n]",VER,4.2),
     ("> y",INK,7.2),
     ("  writing rss_parser (python) ...",MUT,8.0),
     ("  build ok",MUT,9.8),
     ("  preflight: no network, read-only fs ... PASSED",VER,11.0),
     ("  validate: every declared method called ... ok",MUT,13.4),
     ("  installed. snapshot saved.",MUT,15.2),
     ("juma: done. Here is the summary.",INK,16.8)]
    defs=''; body=''
    for i,(t,c,st) in enumerate(lines):
        n=len(t); full=n*CW+4; dur_type=max(0.5,n/22.0)
        t0=st/DUR; t1=(st+dur_type)/DUR
        steps=n
        kts=[0.0,t0]+[t0+(t1-t0)*k/steps for k in range(1,steps+1)]+[0.9,1.0]
        vs=[0,0]+[ (k*CW) for k in range(1,steps+1)]+[full,0]
        kts=[round(k,4) for k in kts]
        y=Y0+i*LH
        defs+='<clipPath id="c%d"><rect x="%d" y="%d" width="940" height="%d"><animate attributeName="width" dur="%ss" repeatCount="indefinite" calcMode="discrete" keyTimes="%s" values="%s"/></rect></clipPath>'%(i,X,y-FS-2,LH,DUR,';'.join(str(k) for k in kts),';'.join(('%.1f'%v) for v in vs))
        body+='<text x="%d" y="%d" font-family="%s" font-size="%d" fill="%s" xml:space="preserve" clip-path="url(#c%d)">%s</text>'%(X,y,MONO,FS,c,i,t.replace('&','&amp;').replace('<','&lt;').replace('>','&gt;'))
    stamp=('<g transform="translate(790 330) rotate(-8)"><rect x="-70" y="-24" width="140" height="48" fill="none" stroke="%s" stroke-width="4"><animate attributeName="opacity" dur="%ss" repeatCount="indefinite" calcMode="discrete" keyTimes="0;%.4f;%.4f;1" values="0;1;0;0"/></rect><text x="0" y="8" text-anchor="middle" font-family="%s" font-weight="700" font-size="24" letter-spacing="4" fill="%s"><animate attributeName="opacity" dur="%ss" repeatCount="indefinite" calcMode="discrete" keyTimes="0;%.4f;%.4f;1" values="0;1;0;0"/>PASSED</text></g>'%(VER,DUR,11.9/DUR,19.5/DUR,MONO,VER,DUR,11.9/DUR,19.5/DUR))
    s=('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d" width="%d" height="%d" role="img" aria-label="Illustrative session: JumaBek has no skill for a task, asks, writes it, checks it in preflight and installs it">'%(W,H,W,H)
     +'<defs>%s</defs>'%defs
     +'<rect width="%d" height="%d" fill="%s"/><rect x="4" y="4" width="%d" height="%d" fill="none" stroke="%s" stroke-width="4"/>'%(W,H,PAPER2,W-8,H-8,INK)
     +'<rect x="4" y="4" width="%d" height="44" fill="%s"/><circle cx="30" cy="26" r="7" fill="%s"/><circle cx="54" cy="26" r="7" fill="%s"/><circle cx="78" cy="26" r="7" fill="%s"/>'%(W-8,INK,VER,'#a8661a','#1f6f6b')
     +'<text x="%d" y="31" text-anchor="end" font-family="%s" font-size="13" fill="%s">illustrative session</text>'%(W-24,MONO,PAPER)
     +body+stamp
     +'<rect x="%d" y="%d" width="9" height="17" fill="%s"><animate attributeName="opacity" values="1;0;1" dur="1s" repeatCount="indefinite"/></rect>'%(X,Y0+10*LH-13,INK)
     +'</svg>')
    open(os.path.join(OUT,'session.svg'),'w',encoding='utf-8').write(s)
banner(); treesvg(); session()
