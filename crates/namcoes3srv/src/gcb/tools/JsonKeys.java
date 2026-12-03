// For every function referencing JSON key strings ("name": or ,"name":): the keys in reference
// order. Output: DECOMP_OUT.
import ghidra.app.script.GhidraScript;
import ghidra.program.model.listing.*;
import ghidra.program.model.symbol.*;
import ghidra.program.model.address.*;
import java.io.*;
import java.util.*;
import java.util.regex.*;

public class JsonKeys extends GhidraScript {
    public void run() throws Exception {
        PrintWriter out = new PrintWriter(new FileWriter(System.getenv("DECOMP_OUT")));
        Pattern p = Pattern.compile("^,?\"([a-z0-9_]+)\":$");
        Map<Function, TreeMap<Address, String>> map = new HashMap<>();
        ReferenceManager rm = currentProgram.getReferenceManager();
        FunctionManager fm = currentProgram.getFunctionManager();
        DataIterator it = currentProgram.getListing().getDefinedData(true);
        while (it.hasNext()) {
            Data d = it.next();
            Object v = d.getValue();
            if (!(v instanceof String)) continue;
            Matcher m = p.matcher((String) v);
            if (!m.matches()) continue;
            for (Reference r : rm.getReferencesTo(d.getAddress())) {
                Function f = fm.getFunctionContaining(r.getFromAddress());
                if (f == null) continue;
                map.computeIfAbsent(f, k -> new TreeMap<>()).put(r.getFromAddress(), m.group(1));
            }
        }
        List<Function> fs = new ArrayList<>(map.keySet());
        fs.sort(Comparator.comparing(Function::getEntryPoint));
        for (Function f : fs) out.println(f.getEntryPoint() + " " + String.join(" ", map.get(f).values()));
        out.close();
    }
}
