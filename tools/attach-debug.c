#include <windows.h>
#include <tlhelp32.h>
#include <stdio.h>
static DWORD find(const char*n){HANDLE s=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0);PROCESSENTRY32 p;p.dwSize=sizeof p;DWORD r=0;if(Process32First(s,&p))do{if(!_stricmp(p.szExeFile,n)){r=p.th32ProcessID;break;}}while(Process32Next(s,&p));CloseHandle(s);return r;}
static void memsweep(HANDLE hp){MEMORY_BASIC_INFORMATION m;unsigned char*a=0;unsigned long long com=0,res=0,fre=0,big=0,priv=0;SYSTEM_INFO si;GetSystemInfo(&si);while(a<(unsigned char*)si.lpMaximumApplicationAddress&&VirtualQueryEx(hp,a,&m,sizeof m)){if(m.State==MEM_COMMIT){com+=m.RegionSize;if(m.Type==MEM_PRIVATE)priv+=m.RegionSize;}else if(m.State==MEM_RESERVE)res+=m.RegionSize;else{fre+=m.RegionSize;if(m.RegionSize>big)big=m.RegionSize;}a=(unsigned char*)m.BaseAddress+m.RegionSize;}printf(" MEM committed=%llu MB (private %llu MB) reserved=%llu MB free=%llu MB largestfree=%llu MB maxaddr=%p\n",com>>20,priv>>20,res>>20,fre>>20,big>>20,si.lpMaximumApplicationAddress);}
static void dumpctx(HANDLE hp,HANDLE ht,EXCEPTION_RECORD*e,int second){
 CONTEXT c;c.ContextFlags=CONTEXT_FULL;GetThreadContext(ht,&c);
 printf("%s code=%08lx addr=%p",second?"SECOND":"first",e->ExceptionCode,e->ExceptionAddress);
 if(e->ExceptionCode==0xc0000005&&e->NumberParameters>=2)printf(" %s %p",e->ExceptionInformation[0]==0?"read":e->ExceptionInformation[0]==1?"write":"exec",(void*)e->ExceptionInformation[1]);
 memsweep(hp);printf("\n eax=%08lx ebx=%08lx ecx=%08lx edx=%08lx esi=%08lx edi=%08lx ebp=%08lx esp=%08lx eip=%08lx\n",c.Eax,c.Ebx,c.Ecx,c.Edx,c.Esi,c.Edi,c.Ebp,c.Esp,c.Eip);
 unsigned char code[16];SIZE_T n;if(ReadProcessMemory(hp,(void*)c.Eip,code,16,&n)){printf(" code:");for(int i=0;i<(int)n;i++)printf(" %02x",code[i]);printf("\n");}
 DWORD st[48];if(ReadProcessMemory(hp,(void*)c.Esp,st,sizeof st,&n)){printf(" stack:");for(int i=0;i<(int)(n/4);i++){printf(" %08lx",st[i]);if(i%8==7)printf("\n      ");}printf("\n");}
 DWORD fr[32];DWORD ebp=c.Ebp;printf(" ebp-chain:");for(int i=0;i<16&&ebp;i++){DWORD f[2];if(!ReadProcessMemory(hp,(void*)ebp,f,8,&n)||n<8)break;printf(" %08lx",f[1]);ebp=f[0];}printf("\n");fflush(stdout);
}
int main(int argc,char**argv){
 const char*name=argc>1?argv[1]:"linuxloader.exe";
 DWORD pid;printf("waiting for %s\n",name);fflush(stdout);
 while(!(pid=find(name)))Sleep(100);
 printf("attach pid %lu\n",pid);fflush(stdout);
 if(!DebugActiveProcess(pid)){printf("attach failed %lu\n",GetLastError());return 1;}
 DebugSetProcessKillOnExit(FALSE);
 DEBUG_EVENT d;int nav=0;
 for(;;){
  if(!WaitForDebugEvent(&d,INFINITE))break;
  DWORD cont=DBG_CONTINUE;
  if(d.dwDebugEventCode==EXCEPTION_DEBUG_EVENT){
   EXCEPTION_RECORD*e=&d.u.Exception.ExceptionRecord;
   if(e->ExceptionCode==EXCEPTION_BREAKPOINT||e->ExceptionCode==0x4000001f){}
   else{cont=DBG_EXCEPTION_NOT_HANDLED;
    HANDLE hp=OpenProcess(PROCESS_ALL_ACCESS,0,d.dwProcessId),ht=OpenThread(THREAD_ALL_ACCESS,0,d.dwThreadId);
    if(!d.u.Exception.dwFirstChance||e->ExceptionCode==0xc0000005||nav<5){ if(d.u.Exception.dwFirstChance)nav++; printf("[tid %lu] ",d.dwThreadId);dumpctx(hp,ht,e,!d.u.Exception.dwFirstChance);}
    CloseHandle(hp);CloseHandle(ht);
   }
  }else if(d.dwDebugEventCode==EXIT_PROCESS_DEBUG_EVENT){printf("exit %lx\n",d.u.ExitProcess.dwExitCode);fflush(stdout);break;}
  else if(d.dwDebugEventCode==LOAD_DLL_DEBUG_EVENT){CloseHandle(d.u.LoadDll.hFile);}
  ContinueDebugEvent(d.dwProcessId,d.dwThreadId,cont);
 }
 return 0;}
