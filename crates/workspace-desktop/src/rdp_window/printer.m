#import <AppKit/AppKit.h>
#import <PDFKit/PDFKit.h>

// Called only by the local Review button. Leave the GPUI update before
// entering AppKit's nested event loop. One active review across all tabs.
int rw_review_pdf(const unsigned char *bytes, size_t length) {
    static BOOL busy;
    if (![NSThread isMainThread] || busy || !bytes || length < 5 || length > 8 * 1024 * 1024)
        return 0;
    NSData *data = [NSData dataWithBytes:bytes length:length];
    if (!data) return 0;
    busy = YES;
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            BOOL started = NO;
            @try {
                PDFDocument *pdf = [[PDFDocument alloc] initWithData:data];
                if (pdf && !pdf.isEncrypted && pdf.allowsPrinting &&
                    pdf.pageCount > 0 && pdf.pageCount <= 100 && NSApp.isActive) {
                    NSPrintInfo *info = [NSPrintInfo.sharedPrintInfo copy];
                    info.jobDisposition = NSPrintSpoolJob;
                    [info.dictionary removeObjectForKey:NSPrintJobSavingURL];
                    NSPrintOperation *op = [pdf printOperationForPrintInfo:info
                        scalingMode:kPDFPrintPageScaleDownToFit autoRotate:YES];
                    op.jobTitle = @"Remote Workspace PDF";
                    op.showsPrintPanel = YES;
                    if (op.showsPrintPanel && op.printPanel &&
                        [op.printInfo.jobDisposition isEqualToString:NSPrintSpoolJob]) {
                        started = YES;
                        [op runOperation];
                    }
                }
            } @catch (NSException *exception) {
                started = NO;
            } @finally {
                busy = NO;
            }
            if (!started && NSApp.isActive) {
                NSAlert *alert = [NSAlert new];
                alert.messageText = @"Cannot review this remote print job.";
                alert.informativeText = @"Use a printable, unencrypted PDF of up to 100 pages.";
                [alert runModal];
            }
        }
    });
    return 1;
}
