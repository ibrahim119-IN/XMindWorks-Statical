"""Exercise the packaged native API and compare an ETABS DXF against the legacy fixture."""
from pathlib import Path
import argparse, ctypes, hashlib, json, shutil, sys
sys.dont_write_bytecode=True
from host_smoke import dxf_data

def geometry(path):
    lines=path.read_text(encoding='utf8',errors='replace').splitlines()
    pairs=[(int(a.strip()),v.strip()) for a,v in zip(lines[::2],lines[1::2])]
    rows=[]
    for k,v in pairs[pairs.index((2,'ENTITIES'))+1:]:
        if (k,v)==(0,'ENDSEC'):break
        if k==0: rows.append([])
        if k in (0,8):rows[-1].append((k,v))
        if k in (10,20,30,11,21,31,42,70,90):rows[-1].append((k,round(float(v),8)))
    return sorted(rows)

def main():
    p=argparse.ArgumentParser()
    p.add_argument('--dll',type=Path,required=True)
    p.add_argument('--out',type=Path,required=True)
    args=p.parse_args()
    folder=args.out.resolve()
    folder.mkdir(exist_ok=False,parents=True)
    fixtures=Path(__file__).resolve().parent/'fixtures'
    base=fixtures/'legacy-frame.dxf'
    ref=fixtures/'legacy-etabs.dxf'
    lib=ctypes.CDLL(str(args.dll.resolve()))
    lib.sb_acad_abi_version.argtypes=[]
    lib.sb_acad_abi_version.restype=ctypes.c_uint32
    lib.sb_acad_free.argtypes=[ctypes.c_void_p]
    lib.sb_acad_free.restype=None
    assert lib.sb_acad_abi_version()==1
    def call(name,*values):
        api=getattr(lib,'sb_acad_'+name)
        api.restype=ctypes.c_void_p
        api.argtypes=[ctypes.c_char_p]*len(values)
        ptr=api(*[None if v is None else (str(v) if isinstance(v,(str,Path)) else json.dumps(v,ensure_ascii=False)).encode('utf8') for v in values])
        assert ptr
        try:return json.loads(ctypes.string_at(ptr))
        finally:lib.sb_acad_free(ptr)
    report={'abi':1,'sha256':hashlib.sha256(args.dll.read_bytes()).hexdigest(),'drawing':{}}
    def tool(name,selection,inputs,saveAs=None):
        label=saveAs or name
        work=folder/label
        work.mkdir()
        try:
            r=call('session_begin',base,{'work_dir':str(work),'selection':selection,'command':name})
            prompts=[]
            for val in inputs:
                if r.get('commit') or not r.get('command'):break
                prompts.append(r['command']['prompt'])
                if val=='enter':answer={'kind':'enter'}
                elif isinstance(val,str):answer={'kind':'token','text':val}
                else:answer={'kind':'point','point':val}
                r=call('session_input',answer)
            assert r.get('commit') and r['commit'].get('dxf'),(name,r.get('status'),r.get('error'),str(r.get('command'))[:320],str(r.get('lines'))[:460])
            commit=r['commit']
            assert commit['added'] or commit['modified']
            dxf=work/'change.dxf'
            shutil.copyfile(commit['dxf'],dxf)
            info=dxf_data(dxf)
            report['drawing'][label]={'new':len(commit['added']),'modified':len(commit['modified']),'status':r['status'],'prompts':prompts,'geometry':info}
            print(label,info['tags'],flush=True)
            return info
        finally:
            assert call('session_end')['status']=='ended'

    output=folder/'اختبار-ETABS.dxf'
    assert call('etabs_plan',base,output.with_suffix('.dwg'),[])['lines']
    assert call('etabs_plan',base,output,[str(output)])['lines']
    assert not output.exists()
    plan=call('etabs_plan',base,output.with_suffix(''),[])
    assert not plan['lines'] and plan['path']==str(output) and not plan['exists'],plan
    r=call('structure_report',base,output)
    assert output.is_file(),r
    assert call('etabs_plan',base,output,[])['exists']
    assert dxf_data(output)['units']==6
    assert geometry(output)==geometry(ref),'ETABS entities differ from the original output'
    report['legacy_geometry_match']=True
    report['etabs']=dxf_data(output)
    report['warnings']=r['lines'][1:]
    print('PASS. ETABS entities, layer names, points, line ends and metre units match the legacy export.',flush=True)
    c=call('connections',base,{'all':True})
    assert c['status']=='completed' and len(c['reports'])==9
    cols=[x['handle'] for x in c['reports'] if x['kind'].lower()=='column']
    assert len(cols)==4,cols
    p1,p2,p3,p4=([9000,0,0],[13500,0,0],[13500,5000,0],[9000,5000,0])
    for n,seq,tag in [
        ('COLUMN',[p1],'0'),('BEAM',[p1,p2,'enter'],'1'),('WALL',[p3,p4,'enter'],'5'),
        ('SLAB',['Type','Flat',p1,p2,p3,p4,'enter'],'2'),
        ('OPENING',[[1000,1900,0],[1800,2650,0]],'3')]:
        assert tag in tool(n,[],seq)['tags']
    assert '6' in tool('COLGROUP',cols,['enter'])['tags']
    assert tool('STRFOOTING',cols,['enter'])['tags'].get('7')==4
    assert tool('STRFOOTSTRIP',cols[:2],['enter'])['tags'].get('7')==1
    strap=tool('BEAM',[],['K','Strap',p1,p2,'enter'],'STRAP')
    assert any(k.startswith('STR SB ') for k in strap['layers'])
    bad=call('session_begin',base,dict(command='STRBEAMDETAIL',selection=[],work_dir=str(folder)))
    assert bad['status']=='failed',bad
    assert call('session_end')['status']=='ended'
    report['unrelated_command_refused']=True
    (folder/'result.json').write_text(json.dumps(report,ensure_ascii=False,indent=2),encoding='utf8')
    print('PASS. Native drawing, selection, foundation tools and exclusion of unrelated commands.',flush=True)

if __name__=='__main__':
    main()
