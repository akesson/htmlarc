import pickle,struct,sys
d=pickle.load(open(sys.argv[1],'rb'))
with open(sys.argv[2],'wb') as f:
    for k,h in d:
        for s in (k,h):
            b=s.encode('utf-8'); f.write(struct.pack('<Q',len(b))); f.write(b)
print(len(d))
