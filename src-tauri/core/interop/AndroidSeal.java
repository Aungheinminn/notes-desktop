import java.nio.file.Files;
import java.nio.file.Path;
import java.security.KeyFactory;
import java.security.KeyPairGenerator;
import java.security.SecureRandom;
import java.security.spec.MGF1ParameterSpec;
import java.security.spec.PKCS8EncodedKeySpec;
import java.util.Base64;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.OAEPParameterSpec;
import javax.crypto.spec.PSource;
import javax.crypto.spec.SecretKeySpec;

/** Seals and opens a note with the same Java calls as the Android app's Vault.kt, to check the Rust side against. */
public class AndroidSeal {
    static final OAEPParameterSpec OAEP =
        new OAEPParameterSpec("SHA-256", "MGF1", MGF1ParameterSpec.SHA1, PSource.PSpecified.DEFAULT);
    static final String TEXT = "Diary\nချစ်သော 🌻";
    static final String DOC = "{\"v\":1}";

    static Cipher rsa(int mode, java.security.Key key) throws Exception {
        Cipher c = Cipher.getInstance("RSA/ECB/OAEPWithSHA-256AndMGF1Padding");
        c.init(mode, key, OAEP);
        return c;
    }

    static byte[] seal(byte[] key, String text) throws Exception {
        byte[] iv = new byte[12];
        new SecureRandom().nextBytes(iv);
        Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
        c.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(key, "AES"), new GCMParameterSpec(128, iv));
        byte[] sealed = c.doFinal(text.getBytes("UTF-8"));
        byte[] out = new byte[12 + sealed.length];
        System.arraycopy(iv, 0, out, 0, 12);
        System.arraycopy(sealed, 0, out, 12, sealed.length);
        return out;
    }

    static String open(byte[] key, byte[] sealed) throws Exception {
        Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
        c.init(Cipher.DECRYPT_MODE, new SecretKeySpec(key, "AES"), new GCMParameterSpec(128, sealed, 0, 12));
        return new String(c.doFinal(sealed, 12, sealed.length - 12), "UTF-8");
    }

    public static void main(String[] args) throws Exception {
        Path dir = Path.of(args[1]);
        Base64.Encoder e = Base64.getEncoder();
        Base64.Decoder d = Base64.getDecoder();
        if (args[0].equals("seal")) {
            KeyPairGenerator pairs = KeyPairGenerator.getInstance("RSA");
            pairs.initialize(2048);
            var pair = pairs.generateKeyPair();
            KeyGenerator keys = KeyGenerator.getInstance("AES");
            keys.init(256);
            byte[] note = keys.generateKey().getEncoded();
            Files.createDirectories(dir);
            Files.writeString(dir.resolve("private"), e.encodeToString(pair.getPrivate().getEncoded()));
            Files.writeString(dir.resolve("public"), e.encodeToString(pair.getPublic().getEncoded()));
            Files.writeString(dir.resolve("android.body"), "sealed1:"
                + e.encodeToString(rsa(Cipher.ENCRYPT_MODE, pair.getPublic()).doFinal(note)) + "." + e.encodeToString(seal(note, TEXT)));
            Files.writeString(dir.resolve("android.doc"), e.encodeToString(seal(note, DOC)));
            return;
        }
        var key = KeyFactory.getInstance("RSA").generatePrivate(new PKCS8EncodedKeySpec(d.decode(Files.readString(dir.resolve("private")))));
        String[] parts = Files.readString(dir.resolve("windows.body")).substring("sealed1:".length()).split("\\.", 2);
        byte[] note = rsa(Cipher.DECRYPT_MODE, key).doFinal(d.decode(parts[0]));
        if (!open(note, d.decode(parts[1])).equals(TEXT)) throw new AssertionError("the text came out wrong");
        if (!open(note, d.decode(Files.readString(dir.resolve("windows.doc")))).equals(DOC)) throw new AssertionError("the doc came out wrong");
        System.out.println("Android's code opened the note sealed by the Windows app");
    }
}
