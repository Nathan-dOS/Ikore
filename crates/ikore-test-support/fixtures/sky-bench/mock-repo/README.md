# Parcel clearinghouse

The clearinghouse follows a consignment from reservation to final settlement. Yard geometry and customs assessments are independent of money movements. A confirmed scale reading supplies billable mass, and a proof of handover supplies a tracking event.

Run cargo test for the operational rules, python -m unittest discover -s jobs for carrier data exchange, node --test tools/*.test.js for the event tools, and dotnet run --project integration for the partner bridge. Configure native with CMake and run CTest. Run the console specs with tsx --test ui/*.test.ts.
