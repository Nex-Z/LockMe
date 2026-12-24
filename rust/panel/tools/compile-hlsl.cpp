// GPUI 0.2.2 only requires the FXC header form below. Windows includes the
// Direct3D compiler even on machines without the standalone Windows SDK tool.
#include <windows.h>
#include <d3dcompiler.h>
#include <cstdio>
#include <cstring>
#ifndef D3D_COMPILE_STANDARD_FILE_INCLUDE
#define D3D_COMPILE_STANDARD_FILE_INCLUDE ((ID3DInclude*)(UINT_PTR)1)
#endif

int main(int argc, char** argv) {
    if (argc != 11 || strcmp(argv[1],"/T") || strcmp(argv[3],"/E")
        || strcmp(argv[5],"/Fh") || strcmp(argv[7],"/Vn") || strcmp(argv[9],"/O3")) return 2;

    FILE* input = fopen(argv[10],"rb");
    if (!input) return 3;
    fseek(input,0,SEEK_END);
    const long size = ftell(input);
    rewind(input);
    if (size < 1 || size > 4*1024*1024) return 4;
    auto data = new char[size];
    if (fread(data,1,size,input) != static_cast<size_t>(size)) return 5;
    fclose(input);
    ID3DBlob *object = nullptr, *messages = nullptr;
    HRESULT result = D3DCompile(data, size, argv[10], nullptr, D3D_COMPILE_STANDARD_FILE_INCLUDE,
                                argv[4], argv[2], D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &object, &messages);
    delete[] data;
    if (messages) {
        fwrite(messages->GetBufferPointer(),1,messages->GetBufferSize(),stderr);
        messages->Release();
    }
    if (FAILED(result) || !object) return 6;
    FILE* header = fopen(argv[6],"wb");
    if (!header) return 7;
    fprintf(header,"const BYTE %s[] = {\n",argv[8]);
    auto bytes = static_cast<const BYTE*>(object->GetBufferPointer());
    for(size_t i=0; i<object->GetBufferSize(); ++i)
        fprintf(header, "%u,%s",static_cast<unsigned>(bytes[i]), (i+1)%24==0 ? "\n":" ");
    object->Release();
    fprintf(header,"\n};\n");
    return fclose(header) != 0;
}
