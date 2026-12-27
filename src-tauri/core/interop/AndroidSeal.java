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

    static final String CODE = "7KQM2XWPH9TR4DVNC8FJ6YMB";

    static byte[] stretch(byte[] salt, int iterations) throws Exception {
        var spec = new javax.crypto.spec.PBEKeySpec(CODE.toCharArray(), salt, iterations, 256);
        return javax.crypto.SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).getEncoded();
    }

    static byte[] keyFileCipher(int mode, byte[] key, byte[] iv, String publicKey, byte[] text) throws Exception {
        Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
        c.init(mode, new SecretKeySpec(key, "AES"), new GCMParameterSpec(128, iv));
        c.updateAAD(publicKey.getBytes("UTF-8"));
        return c.doFinal(text);
    }

    static String field(String json, String name) {
        var m = java.util.regex.Pattern.compile("\"" + name + "\":\\s*\"?([^\",}]+)").matcher(json);
        if (!m.find()) throw new AssertionError("no " + name + " in the key file");
        return m.group(1);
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
            byte[] salt = new byte[16];
            byte[] iv = new byte[12];
            new SecureRandom().nextBytes(salt);
            new SecureRandom().nextBytes(iv);
            String publicKey = e.encodeToString(pair.getPublic().getEncoded());
            byte[] sealed = keyFileCipher(Cipher.ENCRYPT_MODE, stretch(salt, 100_000), iv, publicKey, pair.getPrivate().getEncoded());
            byte[] whole = new byte[12 + sealed.length];
            System.arraycopy(iv, 0, whole, 0, 12);
            System.arraycopy(sealed, 0, whole, 12, sealed.length);
            Files.writeString(dir.resolve("android.key.json"), "{\"format\":2,\"publicKey\":\"" + publicKey
                + "\",\"kdf\":\"PBKDF2WithHmacSHA256\",\"iterations\":100000,\"salt\":\"" + e.encodeToString(salt)
                + "\",\"privateKey\":\"" + e.encodeToString(whole) + "\"}");
            return;
        }
        var key = KeyFactory.getInstance("RSA").generatePrivate(new PKCS8EncodedKeySpec(d.decode(Files.readString(dir.resolve("private")))));
        String[] parts = Files.readString(dir.resolve("windows.body")).substring("sealed1:".length()).split("\\.", 2);
        byte[] note = rsa(Cipher.DECRYPT_MODE, key).doFinal(d.decode(parts[0]));
        if (!open(note, d.decode(parts[1])).equals(TEXT)) throw new AssertionError("the text came out wrong");
        if (!open(note, d.decode(Files.readString(dir.resolve("windows.doc")))).equals(DOC)) throw new AssertionError("the doc came out wrong");
        String file = Files.readString(dir.resolve("windows.key.json"));
        if (!field(file, "format").equals("2") || !field(file, "kdf").equals("PBKDF2WithHmacSHA256")) throw new AssertionError("wrong key file format");
        byte[] whole = d.decode(field(file, "privateKey"));
        byte[] opened = keyFileCipher(Cipher.DECRYPT_MODE, stretch(d.decode(field(file, "salt")), Integer.parseInt(field(file, "iterations"))),
            java.util.Arrays.copyOf(whole, 12), field(file, "publicKey"), java.util.Arrays.copyOfRange(whole, 12, whole.length));
        if (!java.util.Arrays.equals(opened, d.decode(Files.readString(dir.resolve("private"))))) throw new AssertionError("the key file opened to something else");
        System.out.println("Android's code opened the note and the key file made by the Windows app");
    }
}
