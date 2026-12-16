      *> The benchmark job in COBOL: read every 100-byte customer record
      *> of a mainframe file (EBCDIC text, COMP-3 balance, big-endian
      *> COMP count) and total it. Built with GnuCOBOL:
      *>   cobc -x -O2 totals.cbl -o totals_cobol
      *>   ./totals_cobol cobol_benchmark.dat
       IDENTIFICATION DIVISION.
       PROGRAM-ID. TOTALS.
       ENVIRONMENT DIVISION.
       INPUT-OUTPUT SECTION.
       FILE-CONTROL.
           SELECT CUSTOMERS ASSIGN TO WS-PATH
               ORGANIZATION IS SEQUENTIAL
               FILE STATUS IS WS-STATUS.
       DATA DIVISION.
       FILE SECTION.
       FD  CUSTOMERS
           RECORD CONTAINS 100 CHARACTERS.
       01  CUSTOMER-RECORD.
           05  CUST-ID        PIC X(10).
           05  BALANCE        PIC S9(13)V99 COMP-3.
           05  TX-COUNT       PIC S9(9)   COMP.
           05  REC-TYPE       PIC X.
           05  PAYLOAD        PIC X(77).
       WORKING-STORAGE SECTION.
       01  WS-PATH            PIC X(4096).
       01  WS-STATUS          PIC XX.
       01  WS-EOF             PIC X VALUE "N".
       01  WS-RECORDS         PIC S9(18) COMP-5 VALUE 0.
       01  WS-BALANCE         PIC S9(16)V99 COMP-3 VALUE 0.
       01  WS-CENTS           PIC S9(18) COMP-5 VALUE 0.
       01  WS-NEGATIVE        PIC S9(18) COMP-5 VALUE 0.
       01  WS-TX              PIC S9(18) COMP-5 VALUE 0.
       01  WS-TYPE-A          PIC S9(18) COMP-5 VALUE 0.
       01  WS-TYPE-B          PIC S9(18) COMP-5 VALUE 0.
      *> "A" and "B" as the file holds them: EBCDIC C1 and C2.
       01  EBCDIC-A           PIC X VALUE X"C1".
       01  WS-OUT             PIC -(18)9.
       PROCEDURE DIVISION.
           ACCEPT WS-PATH FROM COMMAND-LINE
           OPEN INPUT CUSTOMERS
           IF WS-STATUS NOT = "00"
               DISPLAY "could not open the file: status " WS-STATUS
               STOP RUN RETURNING 1
           END-IF
           PERFORM UNTIL WS-EOF = "Y"
               READ CUSTOMERS
                   AT END
                       MOVE "Y" TO WS-EOF
                   NOT AT END
                       ADD 1 TO WS-RECORDS
                       ADD BALANCE TO WS-BALANCE
                       IF BALANCE < 0
                           ADD 1 TO WS-NEGATIVE
                       END-IF
                       ADD TX-COUNT TO WS-TX
                       IF REC-TYPE = EBCDIC-A
                           ADD 1 TO WS-TYPE-A
                       ELSE
                           ADD 1 TO WS-TYPE-B
                       END-IF
               END-READ
           END-PERFORM
           CLOSE CUSTOMERS
           COMPUTE WS-CENTS = WS-BALANCE * 100
           MOVE WS-RECORDS TO WS-OUT
           DISPLAY "records " FUNCTION TRIM(WS-OUT)
           MOVE WS-CENTS TO WS-OUT
           DISPLAY "balance_cents " FUNCTION TRIM(WS-OUT)
           MOVE WS-NEGATIVE TO WS-OUT
           DISPLAY "negative " FUNCTION TRIM(WS-OUT)
           MOVE WS-TX TO WS-OUT
           DISPLAY "tx_count " FUNCTION TRIM(WS-OUT)
           MOVE WS-TYPE-A TO WS-OUT
           DISPLAY "type_a " FUNCTION TRIM(WS-OUT)
           MOVE WS-TYPE-B TO WS-OUT
           DISPLAY "type_b " FUNCTION TRIM(WS-OUT)
           STOP RUN.
