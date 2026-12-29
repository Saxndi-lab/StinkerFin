import pefile, urllib.request, sys
OFF=0xee451; TS='C516C2E3'
own=pefile.PE(r'C:\Windows\System32\ucrtbase.dll',fast_load=True)
v=own; size=own.OPTIONAL_HEADER.SizeOfImage
print('runner', '%X'%own.FILE_HEADER.TimeDateStamp, hex(size))
def get(url):
    try: return urllib.request.urlopen(urllib.request.Request(url,headers={'User-Agent':'Microsoft-Symbol-Server/10.0'}),timeout=30).read()
    except Exception as e: return None
data=None
for d in [0]+[s*k*0x1000 for k in range(1,14) for s in (1,-1)]:
    data=get(f'https://msdl.microsoft.com/download/symbols/ucrtbase.dll/{TS}{size+d:x}/ucrtbase.dll')
    if data: print('exact file, size',hex(size+d)); break
name='exact' if data else 'runner'
if data: open('u.dll','wb').write(data)
pe=pefile.PE('u.dll' if data else r'C:\Windows\System32\ucrtbase.dll')
ex=sorted((e.address,e.name.decode() if e.name else '?') for e in pe.DIRECTORY_ENTRY_EXPORT.symbols)
near=[e for e in ex if e[0]<=OFF][-4:]+[e for e in ex if e[0]>OFF][:2]
print(name,'exports near',[(hex(a),n) for a,n in near])
print('memcpy',[(hex(a),n) for a,n in ex if n in('memcpy','memmove','memset','strlen','memcmp','strcmp','wcslen')])
for r in pe.DIRECTORY_ENTRY_EXCEPTION:
    if r.struct.BeginAddress<=OFF<r.struct.EndAddress: print('function',hex(r.struct.BeginAddress),hex(r.struct.EndAddress))
b=max(OFF-0x180,0); print('bytes',hex(b),pe.get_data(b,0x200).hex())
