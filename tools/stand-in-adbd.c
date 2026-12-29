// A stand-in for a phone's adbd, on BoringSSL's libssl as adbd is: its pairing service on one port of
// loopback and its connection port on another, each for one computer. What it checks, adbd checks: the
// computer's certificate (RSA, signed by itself), SPAKE2 and the sealed half after it, that the same key
// comes back to connect. tools/old-and-new.py builds and drives it.
//
//     stand-in-adbd <pairing port> <connection port> <code>
//
// The protocol is AOSP's packages/modules/adb: pairing_connection/, pairing_auth/, tls/, protocol.txt.
#include <arpa/inet.h>
#include <openssl/aead.h>
#include <openssl/curve25519.h>
#include <openssl/digest.h>
#include <openssl/ec_key.h>
#include <openssl/err.h>
#include <openssl/evp.h>
#include <openssl/hkdf.h>
#include <openssl/rsa.h>
#include <openssl/ssl.h>
#include <openssl/x509.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define CHECK(x)                                                    \
    do {                                                            \
        if (!(x)) {                                                 \
            fprintf(stderr, "adbd: %s (line %d)\n", #x, __LINE__);  \
            ERR_print_errors_fp(stderr);                            \
            exit(1);                                                \
        }                                                           \
    } while (0)

// The computer's public key as it was shown at pairing, to know it by when it connects.
static uint8_t paired_key[4096];
static int paired_len;

// The key in the certificate the other end showed, as DER; its own signature on it is checked.
static int key_shown(SSL *ssl, uint8_t *out) {
    X509 *cert = SSL_get_peer_certificate(ssl);
    CHECK(cert);
    EVP_PKEY *key = X509_get_pubkey(cert);
    CHECK(key && EVP_PKEY_id(key) == EVP_PKEY_RSA);
    CHECK(X509_verify(cert, key) == 1);
    int len = i2d_PUBKEY(key, &out);
    EVP_PKEY_free(key);
    X509_free(cert);
    return len;
}

// adbd looks at the key itself, not at who vouches for it.
static int take_any(int ok, X509_STORE_CTX *store) {
    return 1;
}

// TLS 1.3 with a P-256 certificate of its own, asking for the computer's.
static SSL_CTX *context(void) {
    SSL_CTX *ctx = SSL_CTX_new(TLS_server_method());
    CHECK(ctx && SSL_CTX_set_min_proto_version(ctx, TLS1_3_VERSION));
    EVP_PKEY *key = EVP_PKEY_new();
    EC_KEY *ec = EC_KEY_new_by_curve_name(NID_X9_62_prime256v1);
    CHECK(EC_KEY_generate_key(ec) && EVP_PKEY_assign_EC_KEY(key, ec));
    X509 *cert = X509_new();
    X509_set_version(cert, 2);
    ASN1_INTEGER_set(X509_get_serialNumber(cert), 1);
    X509_gmtime_adj(X509_getm_notBefore(cert), 0);
    X509_gmtime_adj(X509_getm_notAfter(cert), 86400);
    X509_NAME_add_entry_by_txt(X509_get_subject_name(cert), "CN", MBSTRING_ASC, (const uint8_t *)"Adb", -1, -1, 0);
    X509_set_issuer_name(cert, X509_get_subject_name(cert));
    X509_set_pubkey(cert, key);
    CHECK(X509_sign(cert, key, EVP_sha256()));
    CHECK(SSL_CTX_use_certificate(ctx, cert) && SSL_CTX_use_PrivateKey(ctx, key));
    SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER | SSL_VERIFY_FAIL_IF_NO_PEER_CERT, take_any);
    return ctx;
}

static int listener(int port) {
    int s = socket(AF_INET, SOCK_STREAM, 0), one = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in at = {.sin_family = AF_INET, .sin_port = htons(port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    CHECK(bind(s, (void *)&at, sizeof at) == 0 && listen(s, 4) == 0);
    return s;
}

static SSL *met(SSL_CTX *ctx, int fd) {
    SSL *ssl = SSL_new(ctx);
    SSL_set_fd(ssl, fd);
    CHECK(SSL_accept(ssl) == 1);
    return ssl;
}

static void take(SSL *ssl, void *to, int len) {
    for (int at = 0; at < len;) {
        int n = SSL_read(ssl, (char *)to + at, len - at);
        CHECK(n > 0);
        at += n;
    }
}

static void give(SSL *ssl, const void *from, int len) {
    CHECK(SSL_write(ssl, from, len) == len);
}

// A packet of the pairing's: a version, a kind, a length (big-endian), what it carries.
enum { SPAKE2_MSG = 0, PEER_INFO = 1, PEER_INFO_SIZE = 8192 };

static void give_packet(SSL *ssl, uint8_t kind, const uint8_t *what, uint32_t len) {
    uint8_t head[6] = {1, kind, len >> 24, len >> 16, len >> 8, len};
    give(ssl, head, sizeof head);
    give(ssl, what, len);
}

static uint32_t take_packet(SSL *ssl, uint8_t kind, uint8_t *to, uint32_t room) {
    uint8_t head[6];
    take(ssl, head, sizeof head);
    uint32_t len = head[2] << 24 | head[3] << 16 | head[4] << 8 | head[5];
    CHECK(head[0] == 1 && head[1] == kind && len <= room);
    take(ssl, to, len);
    return len;
}

static void pair(SSL_CTX *ctx, int fd, const char *code) {
    SSL *ssl = met(ctx, fd);
    printf("adbd: pairing by %s %s, group %s\n", SSL_get_version(ssl), SSL_get_cipher(ssl), SSL_get_group_name(SSL_get_group_id(ssl)));
    paired_len = key_shown(ssl, paired_key);

    // The password is the code and 64 bytes that this very connection exports. (adb counts the NUL
    // of its label and of its two names.)
    uint8_t password[256];
    size_t code_len = strlen(code);
    CHECK(code_len + 64 <= sizeof password);
    memcpy(password, code, code_len);
    CHECK(SSL_export_keying_material(ssl, password + code_len, 64, "adb-label", sizeof "adb-label", NULL, 0, 0));
    static const char server[] = "adb pair server", client[] = "adb pair client";
    SPAKE2_CTX *spake = SPAKE2_CTX_new(spake2_role_bob, (const uint8_t *)server, sizeof server, (const uint8_t *)client, sizeof client);
    uint8_t mine[32], theirs[64], shared[64], key[16];
    size_t len;
    CHECK(SPAKE2_generate_msg(spake, mine, &len, sizeof mine, password, code_len + 64));
    uint32_t got = take_packet(ssl, SPAKE2_MSG, theirs, sizeof theirs);
    give_packet(ssl, SPAKE2_MSG, mine, len);
    CHECK(SPAKE2_process_msg(spake, shared, &len, sizeof shared, theirs, got));

    // Each side's half, sealed with the key that came of it: the first of each, so a nonce of 0.
    static const char info[] = "adb pairing_auth aes-128-gcm key";
    CHECK(HKDF(key, sizeof key, EVP_sha256(), shared, len, NULL, 0, (const uint8_t *)info, sizeof info - 1));
    EVP_AEAD_CTX *aead = EVP_AEAD_CTX_new(EVP_aead_aes_128_gcm(), key, sizeof key, 0);
    static const uint8_t nonce[12];
    static uint8_t sealed[PEER_INFO_SIZE + 64], plain[PEER_INFO_SIZE];
    got = take_packet(ssl, PEER_INFO, sealed, sizeof sealed);
    CHECK(EVP_AEAD_CTX_open(aead, plain, &len, sizeof plain, nonce, sizeof nonce, sealed, got, NULL, 0));
    CHECK(len == PEER_INFO_SIZE && plain[0] == 0);  // 0: an RSA public key
    const char *name = strchr((char *)plain + 1, ' ');
    CHECK(name);
    printf("adbd: the computer is %.12s... %s\n", plain + 1, name + 1);
    memset(plain, 0, sizeof plain);
    plain[0] = 1;  // 1: the phone's name
    strcpy((char *)plain + 1, "adb-STANDIN-guid");
    CHECK(EVP_AEAD_CTX_seal(aead, sealed, &len, sizeof sealed, nonce, sizeof nonce, plain, sizeof plain, NULL, 0));
    give_packet(ssl, PEER_INFO, sealed, len);
    SSL_shutdown(ssl);
    SSL_free(ssl);
    close(fd);
}

// A message of adb's: a command, two numbers, the length of what follows (little-endian).
enum { CNXN = 0x4e584e43, STLS = 0x534c5453, OPEN = 0x4e45504f, OKAY = 0x59414b4f, WRTE = 0x45545257, CLSE = 0x45534c43 };
typedef struct {
    uint32_t command, arg0, arg1, length, check, magic;
} message;

static message of(uint32_t command, uint32_t arg0, uint32_t arg1, uint32_t length) {
    return (message){command, arg0, arg1, length, 0, ~command};
}

static void connection(SSL_CTX *ctx, int fd) {
    message m;
    uint8_t data[4096];
    CHECK(read(fd, &m, sizeof m) == sizeof m && m.command == CNXN && m.length < sizeof data);
    CHECK(read(fd, data, m.length) == (int)m.length);
    m = of(STLS, 0x01000000, 0, 0);
    CHECK(write(fd, &m, sizeof m) == sizeof m);
    CHECK(read(fd, &m, sizeof m) == sizeof m && m.command == STLS);
    SSL *ssl = met(ctx, fd);
    uint8_t again[4096];
    CHECK(key_shown(ssl, again) == paired_len && !memcmp(again, paired_key, paired_len));

    static const char banner[] = "device::a stand-in";
    m = of(CNXN, 0x01000001, 1 << 20, sizeof banner - 1);
    give(ssl, &m, sizeof m);
    give(ssl, banner, sizeof banner - 1);
    take(ssl, &m, sizeof m);
    CHECK(m.command == OPEN && m.length < sizeof data);
    uint32_t theirs = m.arg0;
    take(ssl, data, m.length);
    data[m.length] = 0;
    printf("adbd: asked for %s\n", data);
    m = of(OKAY, 7, theirs, 0);
    give(ssl, &m, sizeof m);
    m = of(WRTE, 7, theirs, 6);
    give(ssl, &m, sizeof m);
    give(ssl, "hello\n", 6);
    take(ssl, &m, sizeof m);
    CHECK(m.command == OKAY);
    m = of(CLSE, 7, theirs, 0);
    give(ssl, &m, sizeof m);
    take(ssl, &m, sizeof m);
}

int main(int argc, char **argv) {
    CHECK(argc == 4);
    int pairing = listener(atoi(argv[1])), port = listener(atoi(argv[2]));
    SSL_CTX *ctx = context();
    puts("adbd listens");
    fflush(stdout);
    pair(ctx, accept(pairing, 0, 0), argv[3]);
    connection(ctx, accept(port, 0, 0));
    puts("adbd: done");
    return 0;
}
