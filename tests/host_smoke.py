"""Run this on throwaway files in the AutoCAD 2027 Core Console. No UI or profile setting changes."""
from pathlib import Path
from collections import Counter
import argparse, hashlib, json, os, shutil, subprocess, re, sys

def dxf_data(path):
    lines=path.read_bytes().decode("utf-8","replace").splitlines()
    assert len(lines)%2==0, "Incomplete ASCII export"
    pairs=[(int(k),v.strip()) for k,v in zip(lines[::2],lines[1::2])]
    assert pairs[-1]==(0,"EOF")
    start=pairs.index((2,"ENTITIES"))+1
    rows=[]
    for key,text in pairs[start:]:
        if (key,text)==(0,"ENDSEC"):break
        if key==0: rows.append([])
        rows[-1].append((key,text))
    tags=Counter()
    shapes=Counter()
    for item in rows:
        layer=dict(item).get(8,"")
        shapes[layer+" / "+item[0][1]]+=1
        if (1001,"TYREX_STRUCT") not in item:continue
        powers=item[item.index((1001,"TYREX_STRUCT")):]
        if powers[1]!=(1000,"STRUCTURAL_RECORD"):continue
        vals=[v for k,v in powers if k==1070]
        if len(vals)>=2:tags[vals[1]]+=1
    return dict(units=int(pairs[pairs.index((9,"$INSUNITS"))+1][1]),layers=dict(shapes),tags=dict(tags),bytes=path.stat().st_size,
                sha256=hashlib.sha256(path.read_bytes()).hexdigest())

def run():
    p=argparse.ArgumentParser()
    p.add_argument("--bundle",required=True,type=Path)
    p.add_argument("--out",required=True,type=Path)
    p.add_argument("--acad",default=Path(os.environ['ProgramFiles'])/"Autodesk/AutoCAD 2027",type=Path)
    p.add_argument("--legacy",type=Path,help="Optional legacy R26 commands DLL for the coexistence trial only")
    p.add_argument("--readback",type=Path,help="Optional CadReadback.dll test helper for native DXF import checks")
    p.add_argument("--profile",type=Path,help="Dedicated temporary Core Console profile folder. Allow several GB of space.")
    p.add_argument("--cases",nargs='+',default=['frame','reopen','strip','combine','group','edit','cancel','replace','manual','metres','empty'])
    args=p.parse_args()
    console=args.acad.resolve()/'accoreconsole.exe'
    template=args.acad.resolve()/'UserDataCache/en-us/Template/acadiso.dwt'
    lib=args.bundle.resolve()/'Contents/R26/StaticalBuilder.dll'
    assert lib.is_file() and template.is_file() and console.is_file()
    out=args.out.resolve()
    out.mkdir(exist_ok=True,parents=True)
    profile=args.profile.resolve() if args.profile else out/'isolated-profile'
    results={}
    def one(name,sequence,source=template,legacyFirst=None):
        dest=out/name
        dest.mkdir(exist_ok=False)
        dwg=dest/'sample.dwg'
        shutil.copyfile(source,dwg)
        snapshot=dest/'full.dxf'
        etabs=dest/'structure.dxf'
        def load(a): return ['_.NETLOAD','"'+str(a)+'"']
        both=load(lib)
        if legacyFirst is not None:
            assert args.legacy and args.legacy.is_file()
            original=load(args.legacy.resolve())
            both=original+both if legacyFirst else both+original
        cmds=['_.FILEDIA','0','_.CMDECHO','1','_.OSMODE','0','_.PICKFIRST','1']+both
        for item in sequence:
            if item=='FULL':
                cmds+=['SBDXF',snapshot.as_posix()]
            elif item=='ETABS':
                cmds+=['SBETABSOUT',etabs.as_posix()]
            else:cmds.append(item)
        inspect=bool(args.readback and 'FULL' in sequence and 'ETABS' in sequence and name!='empty')
        if inspect:
            cmds+=load(args.readback.resolve())+['SBTESTREADBACK']
        cmds+=['(princ "SB_TEST_DONE")','_.QUIT','_Yes','']
        script=dest/'trial.scr'
        script.write_text('\n'.join(cmds),encoding='utf-8')
        command=[str(console),'/i',str(dwg),'/s',str(script),'/isolate','SBReview26',str(profile),'/l','en-US']
        raw=dest/'console.bin'
        with raw.open('wb') as stream:
            try:
                r=subprocess.run(command,cwd=dest,stdout=stream,stderr=subprocess.STDOUT,stdin=subprocess.DEVNULL,timeout=75,
                                 env={**os.environ,'SB_TRIAL_DIR':str(dest),'STATICALBUILDER_TRACE':'1'})
                code=r.returncode
            except subprocess.TimeoutExpired:code=124
        data=raw.read_bytes()
        log=data.decode('utf-16-le' if data.count(0)>len(data)//6 else 'utf-8',errors='replace').replace('\r','')
        (dest/'console.log').write_text(log,encoding='utf-8')
        rec={'exit':code,'finished':'SB_TEST_DONE"SB_TEST_DONE"' in log,'commands':re.findall(r'^Command: ((?:SB[A-Z]+|COLUMN|STRSELECT))\s*$',log,re.M)}
        for key,f in [('full',snapshot),('etabs',etabs)]:
            if f.exists():rec[key]=dxf_data(f)
        results[name]=rec
        (dest/'result.json').write_text(json.dumps(rec,ensure_ascii=False,indent=2),encoding='utf-8')
        (out/'host-results.json').write_text(json.dumps(results,ensure_ascii=False,indent=2),encoding='utf-8')
        print(name,code,rec['finished'],rec['commands'],rec.get('full',{}).get('tags'),rec.get('etabs',{}).get('layers'),flush=True)
        assert code==0 and rec['finished'] and not re.search(r'Unknown command "SB|Unhandled Exception|Fatal error|Failed to load assembly|0 selected column\(s\), or',log,re.I),log[-1400:]
        if inspect:
            assert (dest/'readback.json').is_file(),log[-1200:]
            imported=json.loads((dest/'readback.json').read_text(encoding='utf-8-sig'))
            assert imported['source'].lower()=='sample.dwg'
            for kind in ('full','etabs'):
                assert imported[kind]['tags']==rec[kind]['tags']
                assert imported[kind]['units']==rec[kind]['units']
            if name in ('frame','reopen','strip','cancel','replace','manual','metres','legacy-first','builder-first'):
                scale=1 if name=='metres' else 1000
                drawing=sorted((round(x/scale,6),round(y/scale,6)) for x,y in imported['full']['centers'])
                metres=sorted((round(x,6),round(y,6)) for x,y in imported['etabs']['centers'])
                assert drawing and drawing==metres,(drawing,metres)
                if name in ('frame','reopen'):assert metres==[(0,0),(0,4),(5,0),(5,4)]
                if name in ('manual','metres','replace'):assert metres==[(0,0),(5,0)]
            if legacyFirst is not None:
                assert 'ExtremeCAD.Structure' in imported['products'] and 'StaticalBuilder' in imported['products']
                assert sorted(imported['full']['centers'])==[[200,300],[5200,300]],imported
        return rec,log
    def out_ok(rec):
        assert rec['full']['units']==4 and rec['etabs']['units']==6,rec
        assert rec['etabs']['tags']=={}
    def select(kind,layer):return '(sssetfirst nil (ssget "_X" \'((0 . "'+kind+'")(8 . "'+layer+'"))))'
    columns=select('INSERT','STR COL')
    footing=select('LWPOLYLINE','STR FTG')
    if 'frame' in args.cases:
        seq=['SBCOLUMN','0,0','5000,0','5000,4000','0,4000','',
             'SBBEAM','0,0','5000,0','','5000,0','5000,4000','','5000,4000','0,4000','','0,4000','0,0','','',
             'SBWALL','1000,1200','4200,1200','','',
             'SBSLAB','Type','Flat','0,0','5000,0','5000,4000','0,4000','','',
             'SBOPENING','1700,2000','2600,2800','',
             columns,'SBFOOTING','',
             '_.LINE','8000,7100','9000,7600','','_.QSAVE','FULL','ETABS']
        rec,log=one('frame',seq)
        out_ok(rec)
        t=rec['full']['tags']
        assert all(t.get(k)==n for k,n in {'0':4,'1':4,'2':1,'3':1,'5':1,'7':4}.items()),t
        assert rec['full']['layers'].get('0 / LINE')==1
        assert rec['etabs']['layers'].get('DXF Col / LWPOLYLINE')==4
        assert not any('FOOT' in layer.upper() or 'FTG' in layer.upper() or layer.startswith('0 /') for layer in rec['etabs']['layers'])
    if 'reopen' in args.cases:
        rec,log=one('reopen',['FULL','ETABS'],source=out/'frame/sample.dwg')
        out_ok(rec)
        assert rec['full']['tags']==dxf_data(out/'frame/full.dxf')['tags']
        assert rec['etabs']['layers']==dxf_data(out/'frame/structure.dxf')['layers']
    if 'strip' in args.cases:
        rec,log=one('strip',['SBCOLUMN','0,0','3000,0','6200,0','',columns,'SBSTRIP','SBSTRAP','0,0','3000,0','','','FULL','ETABS'])
        out_ok(rec)
        assert rec['full']['tags'].get('7')==1 and rec['full']['tags'].get('1')==1
        assert any('STR SB' in key for key in rec['full']['layers'])
    if 'combine' in args.cases:
        rec,log=one('combine',['SBCOLUMN','0,0','1400,0','',columns,'SBFOOTING','',footing,'SBCOMBINE','FULL'])
        assert rec['full']['tags'].get('7')==1
        assert 'CF1' in (out/'combine/full.dxf').read_bytes().decode('utf-8','ignore')
    if 'group' in args.cases:
        rec,log=one('group',['SBCOLUMN','0,0','3000,0','',columns,'SBCOLGROUP','FULL','ETABS'])
        out_ok(rec)
        assert rec['full']['tags'].get('6')==1
        assert rec['etabs']['layers'].get('DXF Col / LWPOLYLINE')==2
    if 'edit' in args.cases:
        rec,log=one('edit',['SBCOLUMN','0,0','',columns,'SBSET','Width','45',
            'SBSLAB','Type','Flat','-600,-600','4000,-600','4000,3500','-600,3500','','',
            select('LWPOLYLINE','STR SOLID 25,STR FLAT*'),'SBLEVEL','-0.15','','FULL'])
        assert '45x60' in (out/'edit/full.dxf').read_text(encoding='utf8',errors='ignore')
        assert rec['full']['tags'].get('2')==1 and 'SBLEVEL' in rec['commands']
        assert "SBLEVEL: level -0.15 m set on 1 slab" in log,log[-1100:]
    if 'cancel' in args.cases:
        rec,log=one('cancel',['SBCOLUMN','0,0','','FULL','FULL','No','ETABS','ETABS','No','SBDETAILS'])
        out_ok(rec)
        assert log.count('Existing file left unchanged')==2,log[-1500:]
    if 'replace' in args.cases:
        rec,log=one('replace',['SBCOLUMN','0,0','','FULL','ETABS','SBCOLUMN','5000,0','','FULL','Yes','ETABS','Yes'])
        out_ok(rec)
        assert rec['full']['tags'].get('0')==2 and rec['etabs']['layers'].get('DXF Col / LWPOLYLINE')==2
    if 'manual' in args.cases:
        rec,log=one('manual',['SBCOLUMN','0,0','5000,0','','SBFOOTING','_All','','FULL','ETABS'])
        out_ok(rec)
        assert rec['full']['tags'].get('7')==2
    if 'metres' in args.cases:
        rec,log=one('metres',['_.INSUNITS','6','SBCOLUMN','0,0','5,0','','SBBEAM','0,0','5,0','','','FULL','ETABS'])
        assert rec['full']['units']==rec['etabs']['units']==6
        assert rec['etabs']['layers'].get('DXF Col / LWPOLYLINE')==2
    if 'empty' in args.cases:
        rec,log=one('empty',['_.LINE','0,0','1500,2200','','FULL','ETABS'])
        assert rec['full']['layers'].get('0 / LINE')==1 and 'etabs' not in rec
        assert 'nothing was written' in log.lower()
    for name,oldfirst in [('legacy-first',True),('builder-first',False)]:
        if name not in args.cases:continue
        # STRSELECT has already created the two-object pick-first selection for MOVE.
        rec,log=one(name,['SBCOLUMN','0,0','','COLUMN','5000,0','','STRSELECT',
                   '_.MOVE','0,0','200,300','FULL','ETABS'],legacyFirst=oldfirst)
        out_ok(rec)
        assert rec['full']['tags'].get('0')==2 and rec['etabs']['layers'].get('DXF Col / LWPOLYLINE')==2
    assert len(results)==len(set(args.cases)), "Unrecognized or missing test case"
    print('All requested cases complete.',flush=True)

if __name__=='__main__':
    run()
