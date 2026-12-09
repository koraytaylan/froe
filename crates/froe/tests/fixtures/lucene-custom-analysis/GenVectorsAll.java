import java.io.*;

/** Runs GenVectors over several "<family>" stems in one JVM: <stem>.cases.txt to <stem>.vectors.txt. */
public class GenVectorsAll {
    public static void main(String[] args) throws Exception {
        PrintStream original = System.out;
        for (String stem : args) {
            try (FileOutputStream file = new FileOutputStream(stem + ".vectors.txt")) {
                GenVectors.target = new PrintStream(file, true, "UTF-8");
                GenVectors.main(new String[] {stem + ".cases.txt"});
                GenVectors.target.flush();
            }
            original.println("done " + stem);
        }
    }
}
