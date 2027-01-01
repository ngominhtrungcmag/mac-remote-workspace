/* One disposable FreeRDP peer. The test runner supplies an accepted loopback
 * socket, ephemeral identity and throwaway login on inherited pipes. */
#include <freerdp/freerdp.h>
#include <freerdp/peer.h>
#include <freerdp/channels/disp.h>
#include <freerdp/channels/wtsvc.h>
#include <freerdp/crypto/privatekey.h>
#include <freerdp/crypto/certificate.h>
#include <winpr/ntlm.h>
#include <winpr/ssl.h>
#include <winpr/synch.h>
#include <stdio.h>
#include <unistd.h>
#include <openssl/pem.h>
#include <openssl/ssl.h>

static BYTE fixture[16];
static BOOL got_key, got_pointer, got_left, got_right, sound;
static int monitors;
static BOOL resized;
static UINT16 channel;
static BOOL clipboard;
static UINT16 clip_id;
static unsigned clip_step;
static BYTE maximum[8+2*(65536+1)];
static size_t received;

/* Independent MS-RDPECLIP wire peer. No OS clipboard or file integration. */
static BOOL clip_receive(freerdp_peer *peer, const BYTE *p, size_t n) {
    const BYTE empty[]={2,0,0,0,0,0,0,0};
    const BYTE ack[]={3,0,1,0,0,0,0,0};
    const BYTE list[]={2,0,0,0,6,0,0,0,13,0,0,0,0,0};
    const BYTE get[]={4,0,0,0,4,0,0,0,13,0,0,0};
    const BYTE image[]={4,0,0,0,4,0,0,0,8,0,0,0};
    const BYTE fail[]={5,0,2,0,0,0,0,0};
    const BYTE remote[]={5,0,1,0,8,0,0,0,0x2d,0x4e,0x3d,0xd8,0x80,0xde,0,0};
    const BYTE local[]={5,0,1,0,8,0,0,0,0xe9,0,0x3d,0xd8,0x03,0xde,0,0};
    const BYTE malformed[]={5,0,1,0,4,0,0,0,0,0xd8,0,0};
    const BYTE dib_list[]={2,0,0,0,6,0,0,0,8,0,0,0,0,0};
    BYTE dib[52]={5,0,1,0,44,0,0,0,40,0,0,0,1,0,0,0,1,0,0,0,1,0,32,0,
                  [28]=4,[48]=1,2,3,0};
#define MATCH(a) (n==sizeof(a) && !memcmp(p,a,n))
#define SEND(a) peer->SendChannelData(peer,clip_id,a,sizeof(a))
    switch (clip_step++) {
        case 0: return n==24 && p[0]==7 && !memcmp(p+20,"\x02\0\0\0",4);
        case 1: return MATCH(empty) && SEND(ack) && SEND(remote) && SEND(list);
        case 2: return MATCH(ack) && write(1,"L",1)==1;
        case 3: return MATCH(get) && SEND(remote);
        case 4: return MATCH(list) && SEND(ack) && SEND(image);
        case 5: return MATCH(fail) && SEND(get);
        case 6: return MATCH(local) && SEND(list);
        case 7: return MATCH(ack) && write(1,"L",1)==1;
        case 8: return MATCH(get) && SEND(malformed);
        case 9: return MATCH(list) && SEND(ack) && SEND(get);
        case 10:
            if (n!=sizeof(maximum) || memcmp(p,"\x05\0\x01\0\x02\0\x02\0",8)) return FALSE;
            for (size_t i=8;i<n-2;i+=2)
                if (p[i]!='x' || p[i+1]) return FALSE;
            return !p[n-2] && !p[n-1] && SEND(list);
        case 11: return MATCH(ack) && write(1,"L",1)==1;
        case 12: return MATCH(get) && SEND(maximum);
        case 13: return MATCH(dib_list) && SEND(ack) && SEND(get);
        case 14: return MATCH(fail) && SEND(image);
        case 15: return MATCH(dib) && SEND(dib_list);
        case 16: return MATCH(ack) && write(1,"I",1)==1;
        case 17: return MATCH(image) && SEND(dib);
        case 18:
            dib[15]=0x80; /* impossible width, otherwise well formed */
            return MATCH(image) && SEND(dib);
        case 19: return MATCH(list) && SEND(ack) && SEND(get);
        case 20: return MATCH(local) && SEND(list);
        case 21: return MATCH(ack);
        case 22: return MATCH(get) && SEND(remote);
        case 23: return MATCH(get); /* deliberately unanswered; helper must time out */
        case 24: return MATCH(list) && SEND(ack) && SEND(get);
        case 25: return MATCH(fail); /* suspended before the peer could pull */
        default: return FALSE;
    }
#undef MATCH
#undef SEND
}

/* Minimal MS-RDPEDYC v1 peer, one-byte channel id 1. Verify MS-RDPEDISP
 * on the wire independently of the client's monitor layout encoder. */
static BOOL share, share_done, printer;
static UINT16 drive_channel;

/* Minimal MS-RDPDR peer: confirm exactly one device, then exercise real IRPs. */
static BOOL drive_packet(freerdp_peer *peer, const BYTE *p, size_t n) {
    static BYTE confirm[12];
    static BYTE device, file, step;
    static const BYTE caps[]={0x72,0x44,0x50,0x53,1,0,0,0,4,0,8,0,2,0,0,0};
    static const char *paths[]={"\\test",NULL,NULL,NULL,"\\test","\\test","\\test",
        "\\..\\secret","\\link","\\escape\\secret","\\.. /secret","\\",NULL};
    if (n<4 || p[0]!=0x72 || p[1]!=0x44) return FALSE;
    switch (p[2] | p[3]<<8) {
    case 0x4343:
        if (n!=12) return FALSE;
        memcpy(confirm,p,n);
        return TRUE;
    case 0x434e:
        if (printer) {
            BYTE print_caps[]={0x72,0x44,0x50,0x53,1,0,0,0,2,0,8,0,1,0,0,0};
            return peer->SendChannelData(peer,drive_channel,print_caps,sizeof(print_caps)) &&
                   peer->SendChannelData(peer,drive_channel,confirm,sizeof(confirm));
        }
        return peer->SendChannelData(peer,drive_channel,caps,sizeof(caps)) &&
               peer->SendChannelData(peer,drive_channel,confirm,sizeof(confirm));
    case 0x4350: return TRUE;
    case 0x4441:
        if (printer) {
            if (n < 52 || memcmp(p+4,"\1\0\0\0\4\0\0\0",8) || memcmp(p+16,"PRN1",4)) return FALSE;
            device=p[12];
            break;
        }
        if (n!=34 || memcmp(p+4,"\1\0\0\0\10\0\0\0",8) || memcmp(p+16,"Share\0\0\0",8) ||
            memcmp(p+28,"Share",6) || device) return FALSE;
        device=p[12];
        break;
    case 0x4943: {
        if (n<20 || p[4]!=device || p[8]!=step || step>=ARRAYSIZE(paths)) return FALSE;
        BOOL success=!memcmp(p+12,"\0\0\0\0",4);
        if (printer) {
            if (!success) return FALSE;
            if (!step) file=p[16];
            if (step==1 && p[16]!=8) return FALSE;
            if (++step==3) { share_done=TRUE; return TRUE; }
            break;
        }
        if (success!=(step<=1 || step>=11)) return FALSE;
        if (step==0 || step==11) file=p[16];
        if (step==1 && (n!=27 || memcmp(p+20,"example",7))) return FALSE;
        if (step==12 && (n!=40 || memcmp(p+32,"t\0e\0s\0t\0",8))) return FALSE;
        if (++step==ARRAYSIZE(paths)) { share_done=TRUE; return TRUE; }
        break;
    }
    default: return FALSE;
    }
    BYTE request[128]={0x72,0x44,0x52,0x49,device,0,0,0,0,0,0,0,step};
    size_t length=56;
    if (printer) {
        request[8]=file;
        request[16]=step==0 ? 0 : step==1 ? 4 : 2;
        if (step==1) { request[24]=8; memcpy(request+56,"%PDF-1.7",8); length+=8; }
    } else if (paths[step]) {
        request[24]=step==4 ? 2 : 1;
        request[44]=step==5 ? 5 : 1;
        if (step==6) request[49]=0x10;
        for (const char *c=paths[step]; *c; c++,length+=2) request[length]=*c;
        request[52]=length-56;
    } else {
        request[8]=file;
        request[16]=step==1 ? 3 : step==2 ? 4 : step==3 ? 6 : 12;
        request[24]=7;
        if (step==2) { memcpy(request+56,"changed",7); length+=7; }
        if (step==12) { request[20]=1; request[24]=12; request[28]=1; }
    }
    return peer->SendChannelData(peer,drive_channel,request,length);
}

/* Minimal MS-RDPEDYC v1 peer, one-byte channel id 1. Verify MS-RDPEDISP
 * on the wire independently of the client's monitor layout encoder. */
static BOOL receive_channel(freerdp_peer* peer, UINT16 id, const BYTE* p, size_t n,
                            UINT32 flags, size_t total) {
    static const BYTE create[]="\x10\x01" DISP_DVC_CHANNEL_NAME;
    if (share && id==drive_channel && n==total) return drive_packet(peer,p,n);
    if (clipboard && id==clip_id) {
        if (clip_step!=10) return n==total && clip_receive(peer,p,n);
        if (total!=sizeof(maximum) || n>total-received) return FALSE;
        memcpy(maximum+received,p,n);
        received+=n;
        return received<total || clip_receive(peer,maximum,total);
    }
    /* Same area budget (2 Mi pixels) for one or two monitors. */
    const BYTE caps[]={0x30,1, 5,0,0,0, 20,0,0,0, (BYTE)monitors,0,0,0,
        0,monitors==2 ? 4 : 8,0,0, 0,4,0,0};
    static const BYTE layout[]={0x30,1, 2,0,0,0, 56,0,0,0, 40,0,0,0, 1,0,0,0,
        1,0,0,0, 0,0,0,0, 0,0,0,0, 0xa0,5,0,0, 0xc0,3,0,0}; /* 1440x960 */
    /* Two 1024x768 monitors: left primary at (0,0), right at (1024,0). */
    static const BYTE dual[]={0x30,1, 2,0,0,0, 96,0,0,0, 40,0,0,0, 2,0,0,0,
        1,0,0,0, 0,0,0,0, 0,0,0,0, 0,4,0,0, 0,3,0,0};
    static const BYTE right[]={0,0,0,0, 0,4,0,0, 0,0,0,0, 0,4,0,0, 0,3,0,0};
    if (!monitors || id!=channel || n!=total || resized) return FALSE;
    if (n==4 && p[0]==0x50) return peer->SendChannelData(peer,id,create,sizeof(create));
    if (n==6 && !memcmp(p,"\x10\x01\0\0\0\0",6))
        return peer->SendChannelData(peer,id,caps,sizeof(caps));
    if (monitors==2) {
        if (n!=98 || memcmp(p,dual,sizeof(dual)) || memcmp(p+58,right,sizeof(right))) return FALSE;
    } else if (n!=58 || memcmp(p,layout,sizeof(layout))) return FALSE;
    resized=TRUE;
    rdpSettings* s=peer->context->settings;
    return freerdp_settings_set_uint32(s,FreeRDP_DesktopWidth,monitors==2 ? 2048 : 1440) &&
           freerdp_settings_set_uint32(s,FreeRDP_DesktopHeight,monitors==2 ? 768 : 960) &&
           peer->context->update->DesktopResize(peer->context);
}

static BOOL post_connect(freerdp_peer* peer) {
    size_t count=0;
    char** names=WTSGetAcceptedChannelNames(peer,&count);
    BOOL dvc=FALSE, clip=FALSE, drive=FALSE, audio=FALSE;
    for (size_t i=0; names && i<count; ++i) {
        if (!strcmp(names[i],"drdynvc")) dvc=TRUE;
        if (!strcmp(names[i],"cliprdr")) clip=TRUE;
        if (!strcmp(names[i],"rdpdr")) drive=TRUE;
        if (!strcmp(names[i],"rdpsnd")) audio=TRUE;
    }
    free(names);
    if (!dvc || clip!=clipboard || drive!=share || audio!=sound || count!=1+clipboard+share+sound) return FALSE;
    if (share) drive_channel=WTSChannelGetId(peer,"rdpdr");
    if (clipboard) clip_id=WTSChannelGetId(peer,"cliprdr");
    channel=WTSChannelGetId(peer,"drdynvc");
    const rdpSettings* s=peer->context->settings;
    UINT32 w=freerdp_settings_get_uint32(s,FreeRDP_DesktopWidth);
    UINT32 h=freerdp_settings_get_uint32(s,FreeRDP_DesktopHeight);
    BYTE geometry[]={ (BYTE)w,(BYTE)(w>>8),(BYTE)h,(BYTE)(h>>8) };
    return write(STDOUT_FILENO,geometry,sizeof(geometry))==sizeof(geometry);
}
static SECURITY_STATUS account(void* arg, const SEC_WINNT_AUTH_IDENTITY* id,
    const SecBuffer* proof, const BYTE* key, const BYTE* mic, const SecBuffer* data, BYTE* hash) {
    if (!(id->Flags & SEC_WINNT_AUTH_IDENTITY_UNICODE)) return SEC_E_LOGON_DENIED;
    return NTOWFv2FromHashW(fixture,id->User,id->UserLength*2,id->Domain,id->DomainLength*2,hash)
        ? SEC_E_OK : SEC_E_LOGON_DENIED;
}
static BOOL key_event(rdpInput* i, UINT16 flags, UINT8 code) {
    if (code==0x1e) got_key=TRUE;
    return TRUE;
}
static BOOL pointer_event(rdpInput* i, UINT16 flags, UINT16 x, UINT16 y) {
    if (flags==0x0588) got_left=TRUE;
    if (flags==0x0478) got_right=TRUE;
    if (flags==0x0800 && x==(monitors==2 ? 1099 : 75) && y==64) got_pointer=TRUE;
    return TRUE;
}
static BOOL activate(freerdp_peer* peer) {
    BYTE pixels[16*16*3];
    for (int i=0;i<sizeof(pixels);i+=3) {
        pixels[i]=0x22; pixels[i+1]=0x56; pixels[i+2]=0xab;
    }
    BITMAP_DATA tile={.width=16,.height=16,.destRight=15,.destBottom=15,.bitsPerPixel=24,
        .bitmapLength=sizeof(pixels),.bitmapDataStream=pixels};
    BITMAP_UPDATE update={.number=1,.rectangles=&tile,.skipCompression=TRUE};
    if (resized && monitors==2) {
        tile.destLeft=1024;
        tile.destRight=1039;
    }
    if (!peer->context->update->BitmapUpdate(peer->context,&update)) return FALSE;
    if (clipboard && !resized) {
        const BYTE caps[]={7,0,0,0,16,0,0,0,1,0,0,0,1,0,12,0,2,0,0,0,0x3e,0,0,0};
        const BYTE ready[]={1,0,0,0,0,0,0,0};
        if (!peer->SendChannelData(peer,clip_id,caps,sizeof(caps)) ||
            !peer->SendChannelData(peer,clip_id,ready,sizeof(ready))) return FALSE;
    }
    const BYTE announce[]={0x72,0x44,0x6e,0x49,1,0,5,0,1,0,0,0};
    if (share) return peer->SendChannelData(peer,drive_channel,announce,sizeof(announce));
    const BYTE offer[]={0x50,0,1,0};
    return !monitors || resized || peer->SendChannelData(peer,channel,offer,sizeof(offer));
}
/* Stop at the first HTTP request. Never print authorization headers. */
static int gateway_peer(int fd, char *pem) {
    BIO *bio = BIO_new_mem_buf(pem, -1);
    EVP_PKEY *key = PEM_read_bio_PrivateKey(bio, NULL, NULL, NULL);
    X509 *cert = PEM_read_bio_X509(bio, NULL, NULL, NULL);
    SSL_CTX *ctx = SSL_CTX_new(TLS_server_method());
    if (!key || !cert || !ctx || !SSL_CTX_use_certificate(ctx, cert) ||
        !SSL_CTX_use_PrivateKey(ctx, key)) return 10;
    SSL *tls = SSL_new(ctx);
    if (!tls || !SSL_set_fd(tls, fd) || SSL_accept(tls) != 1 || SSL_version(tls) < TLS1_2_VERSION)
        return 11;
    char request[8192];
    int n = SSL_read(tls, request, sizeof(request)-1);
    if (n <= 0) return 0;
    request[n] = 0;
    return !strncmp(request, "RDG_OUT_DATA ", 13) && strstr(request, "Authorization:") ? 12 : 13;
}

int main(int argc, char** argv) {
    alarm(20);
    if (argc != 6) return 1;
    sound=atoi(argv[5]);
    monitors=atoi(argv[2]);
    clipboard=atoi(argv[3]);
    printer=atoi(argv[4])==2;
    share=atoi(argv[4])!=0;
    if (!winpr_InitializeSSL(WINPR_SSL_INIT_DEFAULT)) return 8;
    char secret[128]={0}, pem[8192]={0};
    if (!fgets(secret,sizeof(secret),stdin) || !NTOWFv1A(secret,strlen(secret)-1,fixture)) return 2;
    if (!fread(pem,1,sizeof(pem)-1,stdin)) return 3;
    if (monitors == 3) return gateway_peer(atoi(argv[1]), pem);
    freerdp_peer* peer=freerdp_peer_new(atoi(argv[1]));
    if (!peer || !freerdp_peer_context_new(peer)) return 4;
    rdpSettings* s=peer->context->settings;
    rdpPrivateKey* key=freerdp_key_new_from_pem(pem);
    rdpCertificate* cert=freerdp_certificate_new_from_pem(pem);
    if (!key || !cert || !freerdp_settings_set_pointer_len(s,FreeRDP_RdpServerRsaKey,key,1) ||
        !freerdp_settings_set_pointer_len(s,FreeRDP_RdpServerCertificate,cert,1) ||
        !freerdp_settings_set_bool(s,FreeRDP_NlaSecurity,TRUE) ||
        !freerdp_settings_set_bool(s,FreeRDP_TlsSecurity,FALSE) ||
        !freerdp_settings_set_bool(s,FreeRDP_RdpSecurity,FALSE)) return 5;
    peer->SspiNtlmHashCallback=account;
    peer->PostConnect=post_connect;
    peer->Activate=activate;
    peer->ReceiveChannelData=receive_channel;
    peer->context->input->KeyboardEvent=key_event;
    peer->context->input->MouseEvent=pointer_event;
    if (!peer->Initialize(peer)) return 6;
    for(;;) {
        HANDLE handles[32];
        DWORD count=peer->GetEventHandles(peer,handles,32);
        if (!count || WaitForMultipleObjects(count,handles,FALSE,5000)==WAIT_FAILED ||
            !peer->CheckFileDescriptor(peer)) break;
        if (got_key && got_pointer && got_left && got_right && (!monitors || resized) && (!share || share_done) && (!clipboard || clip_step==26)) return 0;
    }
    return 7;
}
