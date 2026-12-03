// For every nue::protocol class's Merge (slot 7): its callees whose own callees include another
// class's Merge: "helper -> class". Output: DECOMP_OUT.
import ghidra.app.script.GhidraScript;
import ghidra.program.model.symbol.*;
import ghidra.program.model.listing.*;
import ghidra.program.model.address.*;
import java.io.*;
import java.util.*;

public class PbCallees extends GhidraScript {
    public void run() throws Exception {
        PrintWriter out = new PrintWriter(new FileWriter(System.getenv("DECOMP_OUT")));
        FunctionManager fm = currentProgram.getFunctionManager();
        Map<Address, String> merges = new HashMap<>();
        SymbolIterator it = currentProgram.getSymbolTable().getSymbols("vftable");
        while (it.hasNext()) {
            Symbol s = it.next();
            String n = s.getParentNamespace().getName(true);
            if (!n.startsWith("nue::")) continue;
            merges.put(toAddr(getLong(s.getAddress().add(8 * 7))), n);
        }
        Set<Address> done = new HashSet<>();
        for (Address m : merges.keySet()) {
            Function f = fm.getFunctionAt(m);
            if (f == null) continue;
            for (Function c : f.getCalledFunctions(monitor)) {
                if (!done.add(c.getEntryPoint())) continue;
                for (Function d : c.getCalledFunctions(monitor)) {
                    String cls = merges.get(d.getEntryPoint());
                    if (cls != null) out.println("FUN_" + c.getEntryPoint() + " " + cls);
                }
            }
        }
        out.close();
    }
}
