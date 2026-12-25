# sim.py soubor.mct [MiB...] – simulace cache nad zaznamem vyberu expertu (jen cteni ubatch<=8, tj. generovani)
import struct,sys,collections,heapq
import numpy as np
d=open(sys.argv[1],"rb").read(); o=4; assert d[:4]==b"MCT1"
def u(f):
    global o; v=struct.unpack_from("<"+f,d,o); o+=struct.calcsize("<"+f); return v if len(v)>1 else v[0]
nl,nu,ng=u("3I"); G=[]
for _ in range(ng):
    dev,ne,k=u("3I"); ls=[u("I") for _ in range(k)]; sp,ss=u("2d"); hb,dh,al=u("3Q"); nt=u("I"); sz=[u("Q") for _ in range(nt)]
    G.append((ls,sum(sz),hb,dh)); print("skupina",len(ls),"vrstev, expert",round(sum(sz)/2**20,3),"MiB")
steps=[]
while o+12<=len(d):
    il,n,k=struct.unpack_from("<3i",d,o); o+=12
    if o+4*k>len(d): break
    steps.append((il,k//max(n,1),np.frombuffer(d,"<i4",k,o))); o+=4*k
size={}; grp={}
for gi,(ls,s,hb,dh) in enumerate(G):
    for l in ls: size[l]=s; grp[l]=gi
dec=[(il,t,ids) for il,t,ids in steps if t<=8]; ntok=sum(t for il,t,_ in dec if il==G[0][0][0]); nst=sum(1 for il,t,_ in dec if il==G[0][0][0])
print("zaznamu",len(steps),"kroku generovani",nst,"tokenu",ntok,"unikatnich expertu na krok",round(sum(len(set(i.tolist())) for _,_,i in dec)/max(nst,1),1))
seq=[(il,sorted(set(i.tolist()))) for il,t,i in dec]
flat=[(il*256+e) for il,s in seq for e in s]
half=len(seq)//2
cnt=collections.Counter(flat)
def run(policy,mib):
    miss=0;tot=0;mb=0
    for gi,(ls,s,hb,dh) in enumerate(G):
        cap=int(mib*2**20*hb/dh/s); q=[(il*256+np.array(es)).tolist() for il,es in seq if grp[il]==gi]
        if policy=="static-orakl":
            hot=set(k for k,_ in collections.Counter(x for a in q for x in a).most_common(cap)); m=sum(1 for a in q for x in a if x not in hot); t=sum(map(len,q))
        elif policy=="belady":
            nxt={};fut=[]
            for i in range(len(q)-1,-1,-1):
                fut.append([nxt.get(x,1<<60) for x in q[i]])
                for x in q[i]: nxt[x]=i
            fut.reverse(); C={};h=[];m=t=0
            for i,a in enumerate(q):
                for x,f in zip(a,fut[i]):
                    t+=1
                    if x not in C:
                        m+=1
                        while len(C)>=cap:
                            ff,y=heapq.heappop(h)
                            if y in C and C[y]==-ff: del C[y]
                    C[x]=f; heapq.heappush(h,(-f,x))
        elif policy=="lru":
            C=collections.OrderedDict();m=t=0
            for a in q:
                for x in a:
                    t+=1
                    if x in C: C.move_to_end(x)
                    else:
                        m+=1
                        if len(C)>=cap: C.popitem(last=False)
                        C[x]=1
        else: # lfu s utlumem: skore = suma 0.5^(stari/P)
            P=float(policy[3:]);sc={};la={};C=set();m=t=0
            import math
            lam=math.log(2)/(P*len(ls))
            for i,a in enumerate(q):
                for x in a:
                    t+=1; sc[x]=sc.get(x,0)*math.exp(-lam*(i-la.get(x,i)))+1; la[x]=i
                    if x not in C:
                        m+=1
                        if len(C)>=cap:
                            y=min(C-set(a),key=lambda z:math.log(sc[z])+lam*la[z]); 
                            C.discard(y)
                        C.add(x)
        miss+=m;tot+=t;mb+=m*s/2**20
    return 100*(1-miss/tot),mb/ntok
for mib in [float(x) for x in sys.argv[2:]] or [3600]:
    print(f"--- {mib:.0f} MiB"); 
    for p in ("lru","lfu8","lfu32","lfu128","static-orakl","belady"):
        r=run(p,mib); print(f"  {p:13s} trefa {r[0]:5.1f} %  nahrat {r[1]:5.1f} MiB/token",flush=True)
