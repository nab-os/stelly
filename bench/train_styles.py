"""Learns server/src/pipeline/styles.bin: which styles a track is, from how it
sounds, taught by the genres the library's albums are filed under.

    python3 bench/train_styles.py data/stelly.db server/src/pipeline/styles.bin

A linear softmax over CLAP's 512-d audio embedding. Every track is judged by a
model that never heard its artist, and each style's threshold is set there: the
one that keeps RECALL of the tracks filed under it. The table printed is what
each style then lets in of the others: read it before replacing the file. The
order of FAM is `stelly_core::styles::Style`'s, spoken word last.

Written: the mean embedding (512 f32), the weights (513 rows, the last the
bias, of one f32 a style), the thresholds (one f32 a style), little-endian."""
import sqlite3,sys,collections,numpy as np
DB,OUT=sys.argv[1:3]
FAM=[('techno',['techno']),('house',['house']),('trance',['trance']),('dance',['dance','edm']),('electronic',['électronique','electronic','downtempo','trip hop','électronique ou concrète','electronica']),
('dnb',['drum & bass','dubstep',"jungle / drum'n'bass",'jungle']),('hiphop',['hip-hop/rap','rap','hip-hop']),('metal',['metal','hard rock']),('rock',['rock','alternatif et indé','alternative & indie','pop/rock','punk - new wave','punk','rock progressif','indie']),
('pop',['pop','chanson française','j-pop','k-pop','country','folk','french music']),('soul',['r&b','soul','soul/funk/r&b','disco','funk','gospel']),('jazz',['jazz','blues']),('reggae',['reggae','dub','ska & rocksteady','dancehall']),
('calm',['new age','ambient','bandes originales de films','film soundtracks','classique','classical','relaxation','bandes originales','lounge']),('spoken',['diction','enfants','children','livres audio','humour'])]
N=[f for f,_ in FAM]; G={g:i for i,(f,gs) in enumerate(FAM) for g in gs}
db=sqlite3.connect(f'file:{DB}?mode=ro',uri=True)
A=[];Y=[];X=[]
for a,g,c in db.execute("select t.artist_id,al.genre,f.clap_f32 from features f join tracks t on t.id=f.track_id join albums al on al.id=t.album_id where f.clap_f32 is not null"):
    y=G.get((g or '').strip().lower())
    if y is None: continue
    A.append(a or 0);Y.append(y);X.append(np.frombuffer(c,np.float32))
X=np.stack(X);X/=np.linalg.norm(X,axis=1,keepdims=True)+1e-9;A=np.array(A);Y=np.array(Y);K=len(N)
# one artist's thousand mixes are not a thousand examples
cnt=collections.Counter(zip(A.tolist(),Y.tolist())); wa=np.array([1/np.sqrt(cnt[(a,y)]) for a,y in zip(A.tolist(),Y.tolist())])
def fit(tr,seed=0,ep=16):
    rng=np.random.default_rng(seed); mu=X[tr].mean(0); B=np.c_[X-mu,np.ones(len(X))].astype(np.float32)
    w=wa.copy(); 
    for k in range(K): m=(Y==k)&tr; w[m]*=1/np.sqrt(max(w[m].sum(),1e-9))
    w=(w/w[tr].mean()).astype(np.float32); T=np.eye(K,dtype=np.float32)[Y]*.92+.08/K
    W=np.zeros((X.shape[1]+1,K),np.float32);m=np.zeros_like(W);v=np.zeros_like(W);t=0;idx=np.where(tr)[0]
    for e in range(ep):
        lr=.03*(1-e/ep)+.002; rng.shuffle(idx)
        for k in range(0,len(idx),2048):
            b=idx[k:k+2048];z=B[b]@W;z-=z.max(1,keepdims=True);p=np.exp(z);p/=p.sum(1,keepdims=True)
            g=B[b].T@((p-T[b])*w[b][:,None])/len(b)+2e-5*W;t+=1;m=.9*m+.1*g;v=.999*v+.001*g*g
            W-=lr*(m/(1-.9**t))/(np.sqrt(v/(1-.999**t))+1e-8)
    return mu,W,B
def prob(B,W): z=B@W;z-=z.max(1,keepdims=True);p=np.exp(z);return p/p.sum(1,keepdims=True)
ua=np.unique(A);rng=np.random.default_rng(3);fold={a:i%5 for i,a in enumerate(rng.permutation(ua))};f=np.array([fold[a] for a in A])
P=np.zeros((len(Y),K),np.float32)   # every track judged by a model that never heard its artist
for k in range(5): mu,W,B=fit(f!=k,k); P[f==k]=prob(B[f==k],W)
print('top1',round((P.argmax(1)==Y).mean(),3))
# The broad ones, which touch everything, are held to less.
RECALL={n:.75 for n in N}|{'electronic':.6,'rock':.7,'pop':.65,'soul':.65}
th=np.array([np.quantile(P[Y==k,k],1-RECALL[N[k]]) if (Y==k).sum()>20 else 1 for k in range(K)])
# A real part of the track, not a trace: `styles::SHARE`.
IN=(P>=th)&(P>=.2*P.max(1,keepdims=True))
print('share let in by each chosen style (columns = what the track is labelled)'); print(' '*11+' '.join(n[:6].rjust(6) for n in N))
for k in range(K): print(N[k].ljust(11)+' '.join(f'{IN[Y==j,k].mean():6.0%}' for j in range(K)))
mu,W,B=fit(np.ones(len(Y),bool),9)
open(OUT,'wb').write(b''.join(a.astype('<f4').tobytes() for a in (mu,W,th)))
