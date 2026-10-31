import json
rows=[json.loads(l) for l in open('rigs/script-output/rigs.jsonl')]
for r in rows:
    if 'note' in r or 'u2_released' in r: print(r)
S=[r for r in rows if 'chains' in r]; print('seconds',len(S))
print('fill: last belt nonempty at',next((r['t'] for r in S if r['fill_last']>0),None),'saturated',S[100]['fill_items'],S[1000]['fill_items'])
st=[r['stall_items'] for r in S]; print('stall items',max(st),'reached at',st.index(max(st)),'ins status',S[300]['stall_ins'])
for name,i in zip(['base','half','shut','cut'],range(4)):
    p=[r['chains'][i]['packs'] for r in S]
    print(name,'packs t=60',p[60],'t=1340',p[1340],'rate',(p[1340]-p[60])/1280,'furn1/s',(S[1340]['chains'][i]['fired_f1']-S[60]['chains'][i]['fired_f1'])/1280)
print('half speed reads',S[50]['half_speed'])
sh=[r['chains'][2] for r in S]
print('shut: fired 180',sh[180]['fired'],'359',sh[359]['fired'],'status',sh[300]['a2'],sh[300]['a1'],sh[300]['f1'],'last fired at',next((t for t in range(180,360) if sh[t]['fired']==sh[359]['fired']),None),'gears',sh[300]['gears'],'cu',sh[300]['cu'],'f1 fired 180/359',sh[180]['fired_f1'],sh[359]['fired_f1'],'a1',sh[180]['fired1'],sh[359]['fired1'],'f1 stop',next((t for t in range(180,360) if sh[t]['fired_f1']==sh[359]['fired_f1']),None))
print('shut rate after',(sh[1000]['packs']-sh[500]['packs'])/500)
cu=[r['chains'][3] for r in S]
print('cut: fired 180',cu[180]['fired'],'359',cu[359]['fired'],'last fired at',next((t for t in range(180,360) if cu[t]['fired']==cu[359]['fired']),None),'rate after',(cu[1000]['packs']-cu[500]['packs'])/500)
for k in ['r12','r21']:
    print(k,'t300',S[300][k],'t600',S[600][k],'t1000',S[1000][k])
print('r12 rate',(sum(S[1000]['r12'][:2])-sum(S[300]['r12'][:2]))/700,'r21',(S[1000]['r21'][0]-S[300]['r21'][0])/700)
for r in rows:
    if 'poll_t' in r: print('poll t',r['poll_t'],'total',round(r['total'],1),'centre row',[round(x,1) for x in r['grid'][6]])

L=[r['chains'][4] for r in S]
print('long shut from t=60: keys at t=59,200,600,1200,1800')
for x in [59,200,600,1200,1800]:
    d=L[x]; print(x,{k:d[k] for k in ['a2','a1','f1','f2','fired','fired1','fired_f1','f1out','f2out','a1out','a2out','f1in','a1in','a2in','gears','cu']})
print('steady chain sample',{k:S[1200]['chains'][0][k] for k in ['a2','a1','f1','f2','f1out','f2out','a1out','a2out','f1in','a1in','a2in']})
c=[r['chains'][3] for r in S]; print('cut f2out at 180,300,359',c[180]['f2out'],c[300]['f2out'],c[359]['f2out'])
print('r12 furnaces',S[1000]['r12'],'r21',S[1000]['r21'], 'r21 belt at 100,300',S[100]['r21'][1],S[300]['r21'][1])
