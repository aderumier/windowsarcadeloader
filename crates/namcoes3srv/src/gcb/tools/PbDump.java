// For every nue::protocol vftable: decompiles slots 4 (IsInitialized), 7 (MergePartialFromCodedStream),
// 9 (SerializeWithCachedSizes). Output: DECOMP_OUT.
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.*;
import ghidra.program.model.symbol.*;
import ghidra.program.model.listing.*;
import ghidra.program.model.address.*;
import java.io.*;

public class PbDump extends GhidraScript {
    public void run() throws Exception {
        PrintWriter out = new PrintWriter(new FileWriter(System.getenv("DECOMP_OUT")));
        DecompInterface d = new DecompInterface();
        d.openProgram(currentProgram);
        FunctionManager fm = currentProgram.getFunctionManager();
        SymbolIterator it = currentProgram.getSymbolTable().getSymbols("vftable");
        int[] slots = {4, 7, 9};
        String[] names = {"IsInitialized", "Merge", "Serialize"};
        while (it.hasNext()) {
            Symbol s = it.next();
            String n = s.getParentNamespace().getName(true);
            if (!n.startsWith("nue::")) continue;
            for (int i = 0; i < 3; i++) {
                Address fa = toAddr(getLong(s.getAddress().add(8 * slots[i])));
                Function f = fm.getFunctionAt(fa);
                if (f == null) f = createFunction(fa, null);
                out.println("//@@ " + n + " " + names[i] + " " + fa);
                if (f == null) { out.println("// no function"); continue; }
                DecompileResults r = d.decompileFunction(f, 120, monitor);
                out.println(r.decompileCompleted() ? r.getDecompiledFunction().getC() : "// failed");
            }
        }
        out.close();
    }
}
