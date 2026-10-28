#[test]
fn pinned_and_review_followup_libssh2_patches_are_present() {
    let sftp = include_str!("../../../vendor/libssh2-sys-0.3.3/libssh2/src/sftp.c");
    let openssl = include_str!("../../../vendor/libssh2-sys-0.3.3/libssh2/src/openssl.c");
    let publickey = include_str!("../../../vendor/libssh2-sys-0.3.3/libssh2/src/publickey.c");
    let transport = include_str!("../../../vendor/libssh2-sys-0.3.3/libssh2/src/transport.c");

    assert!(sftp.contains("LIBSSH2_FREE(session, data);\n                data = NULL;"));
    assert!(openssl.contains("blocksize < (size_t)(aadlen + authenticationtag)"));
    assert!(publickey.contains("memset(&list[keys], 0,"));
    assert!(publickey.contains("comment_len > LIBSSH2_PACKET_MAXPAYLOAD"));
    assert!(publickey.contains("pkey->receive_packet = NULL;"));
    assert!(publickey.contains("receive_packet_len > LIBSSH2_PACKET_MAXPAYLOAD"));
    assert!(publickey.contains("list[keys].num_attrs > 1024"));
    assert!(publickey.contains("while(p->attrs || p->packet)"));
    assert!(publickey.contains("(size_t)(pkey->listFetch_s - pkey->listFetch_data)"));
    assert!(!publickey.contains("pkey->listFetch_s + "));
    assert!(publickey.contains("else if(rc) {\n            goto err_exit;"));
    assert!(transport.contains("p->total_num < mac_len + 4 + (size_t)blocksize"));
}
